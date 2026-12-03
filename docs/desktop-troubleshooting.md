# Desktop App Troubleshooting

For log locations, see [logging.md](logging.md). For how the app is put together, see the Desktop section of [architecture.md](architecture.md#desktop).

## Where the app keeps its data

Nothing but your notes goes in the vault folder. The app's own data is in its data folder:

| Build | Data folder |
|---|---|
| Windows, installed | `%APPDATA%\dev.nisaba\` (window storage in `%LOCALAPPDATA%\dev.nisaba\`) |
| Windows, portable | `data\` next to `Nisaba.exe`, window storage included |
| Linux | `~/.local/share/dev.nisaba/` |
| macOS | `~/Library/Application Support/dev.nisaba/` |

Inside it:

```
settings.json             recent vaults, newest first; the first opens on launch
nisaba.log
vaults/<key>/             one folder per vault; <key> comes from the vault's path
  vault.json              which folder this is
  upstream.json           the sync server's address and token, if set
  main/workspace.db       the documents and their history
```

Deleting a `vaults/<key>/` folder while the app is closed loses that vault's history and its link to a sync server, not your notes: the next open reads the files again. A portable copy is a folder you can move to a USB drive with the notes.

## Window never opens

1. **WebView2 (Windows).** The window needs the WebView2 runtime, which Windows 11 has. If it is missing or broken, install it from https://developer.microsoft.com/en-us/microsoft-edge/webview2/ or with `winget install Microsoft.EdgeWebView2Runtime`.
2. **Another copy is running.** Only one copy runs at a time; a second launch brings the first window forward. Check the taskbar and Task Manager for `nisaba-desktop.exe` or `Nisaba.exe`.
3. **Check the log** (`nisaba.log`, above) for the error.

## "The folder cannot be found"

The last vault is on a drive that is not connected, or was moved or renamed. Connect the drive and choose Try again, or choose another folder. The app never creates a missing vault folder, and a vault folder that disappears while the app runs (an unplugged drive) deletes nothing: the app shows a notice and writes your changes when the folder is back.

## Development

```bash
npm run dev:desktop                     # web client dev server on port 5173, in the Tauri window
cd apps/desktop/src-tauri && cargo test # includes tests/embedded.rs: the server as the app starts it
npm run test:desktop                    # web end-to-end tests against that server
```

`npm run dev:desktop` needs port 5173 free (`strictPort` in `apps/web/vite.config.ts`); stop any other `npm run dev:web` first.

On Windows, `apps/desktop/tests/smoke-windows.mjs` drives the real window. It copies the built exe into a temp folder as a portable copy, so it does not touch your settings, starts it with WebView2's DevTools port open and drives it with `playwright-core`:

```bash
cd apps/desktop
npx tauri build --debug --no-bundle
npm run test:smoke
```

To inspect a release build the same way, start it with `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222` and open `http://127.0.0.1:9222` in Edge.

## Icon looks cut off or shifted in taskbar/title bar (Windows)

The icon is generated from `apps/desktop/src-tauri/icons/app-icon.svg`. If it appears off-center or clipped:

1. Edit the SVG so the artwork is centered in the 512×512 viewBox.
2. Regenerate icons: `cd apps/desktop && npx tauri icon src-tauri/icons/app-icon.svg`
3. Do a **clean rebuild** so the exe picks up the new icon:
   ```powershell
   Remove-Item -Recurse -Force apps/desktop/src-tauri/target
   npm run build:desktop
   ```
4. **Clear Windows icon cache** (icons are cached by filename):
   - Close the app and unpin from taskbar if pinned
   - In Task Manager, end `explorer.exe`, then File → Run new task → `explorer`
   - Or run `ie4uinit.exe -show` to refresh
