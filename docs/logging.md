# Logging in Nisaba

Structured logging across sync server, web app, and desktop app. Use for debugging and correlating issues across components.

## Log format

All logs use a consistent format:

```
[ISO timestamp] [component] [LEVEL] message key=value ...
```

Example:
```
[2025-03-10T12:00:00.123Z] [desktop:App] [INFO] selectFile path="notes/foo.md"
[2025-03-10T12:00:00.124Z] [sync-server] [DEBUG] api_get_file doc_id="notes/foo.md" len=1024
```

## Sync server

**Env vars:**
- `RUST_LOG` — Level filter (default: `nisaba_sync_server=info,tower_http=info`)
- `NISABA_SYNC_LOG` — Log file path (optional). When set, logs append to this file.
- `NISABA_SYNC_LOG_JSON` — Set to `1` for JSON lines (easier to parse).

**Examples:**
```bash
# Debug logs to stdout
RUST_LOG=nisaba_sync_server=debug cargo run

# JSON to file (for log aggregation)
NISABA_SYNC_LOG=./sync.log NISABA_SYNC_LOG_JSON=1 cargo run

# Human-readable to file
NISABA_SYNC_LOG=./sync.log cargo run
```

**Search:**
```bash
grep "doc_id=" sync.log
grep "ERROR" sync.log
grep "api_get_file" sync.log
```

## Desktop app (Tauri)

**Rust backend:** Uses `tracing`. Set `RUST_LOG=nisaba_desktop=debug` for verbose output.

**Frontend:** Logs go to:
1. Browser devtools console (DevTools → Console)
2. Log file: `%APPDATA%\dev.nisaba\logs\nisaba-desktop.log` (Windows) or equivalent on macOS/Linux

**Debug mode:** In dev (`npm run dev:desktop`), debug logs are enabled. Log file is written automatically.

**Search:**
```powershell
# Windows
Select-String -Path "$env:APPDATA\dev.nisaba\logs\nisaba-desktop.log" -Pattern "selectFile"
```

## Web app

**Console only.** Open DevTools (F12) → Console.

**Debug mode:** In the browser console:
```js
localStorage.setItem('nisaba_debug', '1');
location.reload();
```
Then clear to disable: `localStorage.removeItem('nisaba_debug'); location.reload();`

## Correlating logs

1. Note the timestamp when an issue occurs.
2. Search all logs for that timestamp (e.g. `2025-03-10T12:00:00`).
3. Filter by component: `desktop`, `web`, `sync-server`.
4. Follow a flow: e.g. `selectFile` (desktop) → `api_get_file` (sync) → `peer: client disconnected`.

## Log levels

- **DEBUG** — Detailed flow (file ops, sync events)
- **INFO** — Normal operations (connect, open file)
- **WARN** — Recoverable issues (empty doc_id, not found)
- **ERROR** — Failures (exceptions, API errors)
