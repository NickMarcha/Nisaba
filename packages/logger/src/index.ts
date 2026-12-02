/**
 * Structured logger for Nisaba frontends (web + desktop).
 * Output format: [ISO timestamp] [component] [level] message key=value ...
 * Enables grep/search across logs and correlation by timestamp.
 */

export type LogLevel = 'debug' | 'info' | 'warn' | 'error';

const LEVEL_ORDER: Record<LogLevel, number> = {
  debug: 0,
  info: 1,
  warn: 2,
  error: 3,
};

let minLevel: LogLevel = 'info';
let componentPrefix = '';
let writeToFile: ((line: string) => void) | null = null;

/** Enable debug logs. Call early, e.g. from main.ts. */
export function setLogLevel(level: LogLevel): void {
  minLevel = level;
}

/** Set default component prefix for this logger instance. */
export function setComponent(component: string): void {
  componentPrefix = component;
}

/** For Tauri: register a callback to write logs to a file. */
export function setLogWriter(fn: (line: string) => void): void {
  writeToFile = fn;
}

/** Check if we're in Tauri. __TAURI__ only exists with withGlobalTauri, which is off. */
export function isTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

function shouldLog(level: LogLevel): boolean {
  return LEVEL_ORDER[level] >= LEVEL_ORDER[minLevel];
}

function formatData(data?: Record<string, unknown>): string {
  if (!data || Object.keys(data).length === 0) return '';
  return Object.entries(data)
    .map(([k, v]) => `${k}=${JSON.stringify(v)}`)
    .join(' ');
}

function emit(level: LogLevel, component: string, message: string, data?: Record<string, unknown>): void {
  if (!shouldLog(level)) return;

  const ts = new Date().toISOString();
  const comp = componentPrefix ? `${componentPrefix}:${component}` : component;
  const extra = formatData(data);
  const line = extra
    ? `[${ts}] [${comp}] [${level.toUpperCase()}] ${message} ${extra}`
    : `[${ts}] [${comp}] [${level.toUpperCase()}] ${message}`;

  if (writeToFile) {
    try {
      writeToFile(line);
    } catch {
      // Fallback to console if file write fails
    }
  }

  switch (level) {
    case 'debug':
      console.debug(line);
      break;
    case 'info':
      console.info(line);
      break;
    case 'warn':
      console.warn(line);
      break;
    case 'error':
      console.error(line);
      break;
  }
}

/** Create a logger scoped to a component. */
export function createLogger(component: string) {
  return {
    debug: (msg: string, data?: Record<string, unknown>) => emit('debug', component, msg, data),
    info: (msg: string, data?: Record<string, unknown>) => emit('info', component, msg, data),
    warn: (msg: string, data?: Record<string, unknown>) => emit('warn', component, msg, data),
    error: (msg: string, data?: Record<string, unknown>) => emit('error', component, msg, data),
  };
}

/** Default logger for ad-hoc use. */
export const log = createLogger('app');
