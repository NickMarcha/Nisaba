# Desktop App Troubleshooting

For structured logging across server, web, and desktop, see [logging.md](logging.md).

## Window never opens

### 1. Port 1420 in use

If you see `Error: Port 1420 is already in use`, a previous Vite process is still running.

**Fix:** Kill the process, then run again:

```powershell
# Find process using port 1420
netstat -ano | findstr :1420

# Kill it (replace PID with the number from the output)
taskkill /PID <PID> /F
```

### 2. Try running from the desktop app directory

```bash
npm run dev:desktop:direct
```

This runs Tauri from `apps/desktop` directly instead of via the workspace.

### 3. WebView2 (Windows)

Tauri on Windows requires the WebView2 runtime. If the window never appears, install or repair it:

- Download: https://developer.microsoft.com/en-us/microsoft-edge/webview2/
- Or run: `winget install Microsoft.EdgeWebView2Runtime`

### 4. Run the built app manually

1. Start Vite in one terminal: `cd apps/desktop && npm run dev`
2. In another terminal, run the built exe: `apps\desktop\src-tauri\target\debug\nisaba-desktop.exe`

If the window opens, the issue is with the dev script flow. If it still doesn't open, the issue may be WebView2 or the app itself.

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

## Sync server: "broadcast failed to sent sync message"

When clients disconnect, the sync server may log `broadcast failed to sent sync message`. This comes from the yrs-axum crate when it tries to send to a closed WebSocket. It is harmless and can be ignored. Sync continues to work for connected clients.
