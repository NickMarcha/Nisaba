# Logging in Nisaba

Where each part of Nisaba writes its logs, and how to get more detail.

## Sync server

`crates/nisaba-server` logs to stdout with `tracing`. `RUST_LOG` sets the filter (default `info`):

```bash
RUST_LOG=nisaba_server=debug cargo run
docker compose logs -f nisaba
```

## Desktop app

The desktop app runs the same server inside it, so its log holds both the app's lines (`nisaba_desktop`) and the server's (`nisaba_server`). They go to stderr and to `nisaba.log` in the app's data folder:

| Build | Log file |
|---|---|
| Windows, installed | `%APPDATA%\dev.nisaba\nisaba.log` |
| Windows, portable | `data\nisaba.log` next to `Nisaba.exe` |
| Linux | `~/.local/share/dev.nisaba/nisaba.log` |
| macOS | `~/Library/Application Support/dev.nisaba/nisaba.log` |

The file starts over when it passes 4 MB at launch. `RUST_LOG` works as for the server; the default is `nisaba_desktop=info,nisaba_server=info`:

```powershell
$env:RUST_LOG = "nisaba_desktop=debug,nisaba_server=debug"; & <path to Nisaba.exe>
```

The page in the window logs to its own console like the web client below. In a debug build, right-click and choose Inspect to open the developer tools.

## Web client

The web client logs to the browser console in this format:

```
[ISO timestamp] [component] [LEVEL] message key=value ...
```

The component is `web` in a browser and `desktop` in the desktop window. To turn on debug lines, run this in the console:

```js
localStorage.setItem('nisaba_debug', '1');
location.reload();
```

Turn them off with `localStorage.removeItem('nisaba_debug'); location.reload();`.

## Correlating logs

Server lines and client lines both carry timestamps. Note when a problem happened and search both for that time. The server's view of the vault and the upstream link is also at `/api/vault/status` and `/api/upstream/status`, which the Settings page shows.
