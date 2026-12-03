// Server address, token, workspace and display name, kept in localStorage.
//
// The address field takes the token along, as before:
//   https://notes.example.com#token=abc
//   http://localhost:8765?token=abc&workspace=team
// Opening the page as https://host/#token=abc stores the token and removes it
// from the address bar.
import { parseServerAddress } from './lib/serverUrl.ts';

const SERVER_URL_KEY = 'nisaba-web-server-url';
const NAME_KEY = 'nisaba-web-name';

export interface ServerSettings {
  http: string;
  ws: string;
  token: string | null;
  workspace: string;
  /** Name for this browser's storage of the workspace. Defaults to the address; the desktop app sets one per vault, since its port changes. */
  store?: string;
}

/** In dev the server runs separately; in a deployment the server also serves this page. */
function defaultServerUrl(): string {
  return import.meta.env.DEV ? 'http://localhost:8765' : window.location.origin;
}

export function getServerUrl(): string {
  return localStorage.getItem(SERVER_URL_KEY) ?? defaultServerUrl();
}

export function setServerUrl(url: string): void {
  if (url.trim()) localStorage.setItem(SERVER_URL_KEY, url.trim());
  else localStorage.removeItem(SERVER_URL_KEY);
}

export function captureTokenFromLocation(): void {
  const m = window.location.hash.match(/token=([^&]*)/);
  if (!m) return;
  setServerUrl(`${parseServerAddress(getServerUrl()).http}#token=${m[1]}`);
  history.replaceState(null, '', window.location.pathname + window.location.search);
}

export function parseServerSettings(raw: string): ServerSettings {
  let workspace = 'main';
  const m = raw.match(/[?#&]workspace=([^&#]*)/);
  if (m) {
    workspace = decodeURIComponent(m[1]) || 'main';
    raw = raw.replace(/[?#&]workspace=[^&#]*/, '');
  }
  const addr = parseServerAddress(raw);
  return { http: addr.http, ws: addr.ws, token: addr.token, workspace };
}

export function serverSettings(): ServerSettings {
  return parseServerSettings(getServerUrl());
}

/** The name other people see next to this browser's cursor. */
export function getName(): string {
  let name = localStorage.getItem(NAME_KEY);
  if (!name) {
    name = `Guest ${Math.floor(100 + Math.random() * 900)}`;
    localStorage.setItem(NAME_KEY, name);
  }
  return name;
}

export function setName(name: string): void {
  if (name.trim()) localStorage.setItem(NAME_KEY, name.trim());
}

/** A colour class for a name, so a person keeps one colour (see `.peer-*` in App.svelte). */
export function colorClassFor(name: string): string {
  let h = 0;
  for (const c of name) h = (h * 31 + c.codePointAt(0)!) >>> 0;
  return `peer-${h % 6}`;
}
