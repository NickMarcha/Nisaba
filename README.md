# Nisaba

![Nisaba logo](apps/web/src/lib/nisaba-logo.svg)

A self-hostable, local-first knowledge system built around **Markdown as the source of truth**, with **real-time collaboration**, **relational views**, and **portable data**.

The goal is to combine the strengths of Obsidian and Notion while avoiding vendor lock-in.

## Motivation

Most knowledge management tools force a trade-off:

| System   | Strength                                 | Weakness               |
| -------- | ---------------------------------------- | ---------------------- |
| Obsidian | Markdown files, local ownership          | Poor collaboration     |
| Notion   | Realtime collaboration, relational views | Proprietary data model |

Nisaba aims to combine both: Markdown portability, local-first editing, realtime collaboration, relational views, self-hostable infrastructure.

## Status

Rebuilt in December 2026; see [Architecture](docs/architecture.md) and [Roadmap](docs/roadmap.md). The sync server is `crates/nisaba-server`, the web client `apps/web`, and the desktop app `apps/desktop` runs the same web client with the server built in. The March 2026 prototype is gone. The desktop app is new and has only been tried on Windows, so keep backups of your notes (a git repository of the vault folder works).

## Desktop app

`apps/desktop` is a Tauri window around the web client. It runs the sync server inside the app on a folder of Markdown files you choose (the vault), so the files stay ordinary files: edit them in Nisaba, vim, VS Code, Obsidian or with git, and the changes merge.

- Choose a folder, switch between recent ones, and the last one opens on launch.
- Works with no server. To share notes with other devices, enter a Nisaba server's address and token in Settings; the app syncs when it can reach it and keeps working when it cannot.
- If many files disappear from the folder at once, the deletes are held back until you confirm them or put the files back. If the folder itself disappears (an unplugged drive), nothing is deleted, and changes are written when it is back.
- Windows installer and portable zip, Linux AppImage, `.deb`, `.rpm` and the AUR package `nisaba-bin`. See [Deployment](docs/deployment.md).

## Web client

`apps/web` talks to `crates/nisaba-server` over its sync protocol. Each note is a Loro document, and the server writes it out as a `.md` file. The desktop app shows the same client.

- File tree from the vault manifest. Create, rename (a rename takes a path, so it also moves between folders) and delete notes.
- CodeMirror editor with live preview, plus source, split and read modes. Other people's cursors show with their name. Undo only undoes your own typing.
- A properties form for the frontmatter. When a note's `type` has a schema in `.nisaba/schemas/`, the form follows it: a dropdown for `select`, checkboxes for `multi_select`, a date picker, a number field, a checkbox, and suggestions for `relation`.
- Search over file names, titles and bodies, and a backlinks and links panel under each note. Both run on an index in the browser: SQLite (WebAssembly) in a worker, stored in the origin private file system, built from the notes the browser already holds. It works offline and updates as notes change, here, in other browsers or on disk.
- Table, kanban and calendar views. A view is a file in `.nisaba/views/` with filters, sort, visible properties, and the property to group by or the date property. Editing a cell, dragging a kanban card or moving a calendar entry changes the note's frontmatter. Tables only draw the rows on screen, so a 2,000-row table opens in well under a second.
- Works offline. A service worker caches the app and IndexedDB keeps the notes. Edits made offline are sent on reconnect, and a reload while offline keeps them.
- Merges without asking. When two people changed the same property or the same lines while apart, a notice above the note shows both versions, with a button to use either one.
- A Changes tab lists the notes others changed since you were last here, with who changed them.
- History for each note: sessions by person and device, a comparison of any two versions, restoring one property, one block of lines or the whole note, and named versions.
- One tab per browser edits. Other tabs for the same server are read-only, show changes as they arrive, and can take over with "Edit in this tab".

## Core Principles

- **Files you own.** Notes are standard `.md` files that any editor can open, with no export step. Edits made outside Nisaba merge back in.
- **Round-trip rule.** Markdown → document → views → Markdown. Nothing exists that can't survive that cycle.
- **No custom Markdown dialect.** Standard Markdown body, YAML frontmatter, wikilinks.
- **Offline first.** Desktop and browser work without a connection and merge on reconnect.
- **UI first.** Regular users work through the UI. SQL and MCP are there for power users.

## Development

Building the web client also compiles `crates/nisaba-core` to WebAssembly, which needs the `wasm32-unknown-unknown` Rust target and the `wasm-bindgen` CLI at the version in `crates/nisaba-core/Cargo.lock` (the build says which version if it is missing):

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
```

```bash
npm install
npm run dev:server  # Sync server (crates/nisaba-server) on port 8765, for the web client
npm run dev:web     # Web client on http://localhost:5173
npm run dev:desktop # Desktop app: the web client's dev server in a Tauri window, with the server built in
npm run build:desktop # Desktop installers (needs TAURI_SIGNING_PRIVATE_KEY for the updater files)
```

On Arch-based systems the AppImage step fails in linuxdeploy's `strip`; build with `NO_STRIP=true npm run build:desktop` (see [desktop troubleshooting](docs/desktop-troubleshooting.md#development)).

To try the web client on a folder of notes, run the server in vault mode, then open http://localhost:5173/#token=dev:

```bash
cd crates/nisaba-server
NISABA_VAULT_DIR=~/Notes NISABA_TOKEN=dev cargo run
```

To serve the built web client from the server, as a deployment does, then open http://localhost:8765/#token=dev:

```bash
npm run build:web
cd crates/nisaba-server
NISABA_WEB_DIR=../../apps/web/dist NISABA_TOKEN=dev cargo run --release
```

The service worker only runs in a production build. Browsers only allow it, and the Web Locks API behind the one-writing-tab rule, on `https://` or `localhost`. Over plain `http://` from another host every tab writes, as before.

End-to-end tests for the web client build the server and the client, start the server in vault mode on a temporary folder, and drive headless browsers (Edge on Windows, Chrome elsewhere, then Playwright's Chromium; `BROWSER=<channel>` or `CHROME_PATH=<executable>` picks another). The checks are listed at the top of `apps/web/tests/run.ts`. `npm run test:desktop` runs the same checks against the server as the desktop app starts it, with the page on another origin like the app's window. CI runs both on Linux.

```bash
npm run test:web
npm run test:desktop
```

The desktop app's Rust tests start its server the way the app does and sync a file through it. On Windows, a smoke test opens the real window and drives it over WebView2's DevTools port:

```bash
cd apps/desktop/src-tauri && cargo test
cd apps/desktop && npx tauri build --debug --no-bundle && npm run test:smoke
```

## Project structure

```
nisaba/
  apps/
    desktop/       # Tauri window around apps/web, with crates/nisaba-server running inside (src-tauri)
    web/           # Svelte web client on Loro (talks to crates/nisaba-server)
  crates/
    nisaba-core/   # Rust core: parse, project, diff, index rows and queries, schemas, views (native and WebAssembly)
    nisaba-server/ # Rust sync server: Loro docs, SQLite per workspace, vault mode, upstream sync
  spikes/
    loro-offline/  # Loro merge behaviour tests
    loro-sync/     # Editor, sync server and file bridge tests
```

## Documentation

- [Architecture](docs/architecture.md) — Components, tech stack, data flow, deployment
- [Design Principles](docs/design-principles.md) — Philosophy, constraints, decision log
- [Roadmap](docs/roadmap.md) — MVP scope, future work
- [Supported Workflows](docs/supported-workflows/README.md) — Target workflows extracted from real use cases
- [Testing Multi-View Workflow](docs/testing-multi-view-workflow.md) — How to test table, kanban, calendar views
- [Deployment and releases](docs/deployment.md) — Docker, Tailscale, Cloudflare, release workflow, AUR
- [Desktop troubleshooting](docs/desktop-troubleshooting.md) — Where the app keeps its data, logs, WebView2, dev tips

## License

AGPL-3.0. See [LICENSE](LICENSE).
