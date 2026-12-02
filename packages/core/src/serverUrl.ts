/**
 * Parse a sync server address as the user types it.
 *
 * The access token can ride along in the address, so one field is enough:
 *   https://nisaba.example.com?token=abc
 *   https://nisaba.example.com#token=abc
 *   ws://localhost:8765
 */
export interface ServerAddress {
  /** Base URL for REST calls, e.g. https://nisaba.example.com */
  http: string;
  /** Base URL for WebSocket sync, e.g. wss://nisaba.example.com */
  ws: string;
  token: string | null;
}

export function parseServerAddress(raw: string): ServerAddress {
  let s = raw.trim();
  let token: string | null = null;
  const m = s.match(/[?#&]token=([^&#]*)/);
  if (m) {
    token = decodeURIComponent(m[1]) || null;
    s = s.replace(/[?#&]token=[^&#]*/, '');
  }
  s = s.replace(/[?#]$/, '').replace(/\/+$/, '').replace(/\/sync$/, '');
  const http = s.replace(/^ws(s?):/, 'http$1:');
  const ws = http.replace(/^http(s?):/, 'ws$1:');
  return { http, ws, token };
}

/** Headers for REST calls. */
export function authHeaders(addr: ServerAddress): Record<string, string> {
  return addr.token ? { Authorization: `Bearer ${addr.token}` } : {};
}

/** Query params for y-websocket (browsers can't set headers on WebSockets). */
export function wsParams(addr: ServerAddress): Record<string, string> {
  return addr.token ? { token: addr.token } : {};
}
