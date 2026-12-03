# Nisaba

![Nisaba logo](packages/ui/src/lib/nisaba-logo.svg)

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

Rebuilding (December 2026); see [Architecture](docs/architecture.md) and [Roadmap](docs/roadmap.md). The new sync server is in `crates/nisaba-server`, and the web client in `apps/web` now runs on it. The desktop app and `apps/sync-server` are still the March 2026 prototype described below. Its sync is unreliable, so keep backups of anything you put in it.

## Prototype features

- **Desktop (Tauri):** Open a vault folder, tree file list, Markdown editor (raw/edit/split/read), Blocks and Links views, rename and create notes. Sync indicator for unsynced files. File watcher and close handler.
- **Sync server:** Yjs WebSocket, SQLite persistence. `GET/PUT /api/files`. CORS for web client.
- **Relationships:** Wikilink autocomplete, frontmatter relations, Links view (outbound + backlinks).

## Web client (rebuild)

`apps/web` talks to `crates/nisaba-server` over its sync protocol. Each note is a Loro document, and the server writes it out as a `.md` file.

- File tree from the vault manifest. Create, rename (a rename takes a path, so it also moves between folders) and delete notes.
- CodeMirror editor with live preview, plus source, split and read modes. Other people's cursors show with their name. Undo only undoes your own typing.
- A properties form for the frontmatter. When a note's `type` has a schema in `.nisaba/schemas/`, the form follows it: a dropdown for `select`, checkboxes for `multi_select`, a date picker, a number field, a checkbox, and suggestions for `relation`.
- Search over file names, titles and bodies, and a backlinks and links panel under each note. Both run on an index in the browser: SQLite (WebAssembly) in a worker, stored in the origin private file system, built from the notes the browser already holds. It works offline and updates as notes change, here, in other browsers or on disk.
- Table, kanban and calendar views. A view is a file in `.nisaba/views/` with filters, sort, visible properties, and the property to group by or the date property. Editing a cell, dragging a kanban card or moving a calendar entry changes the note's frontmatter. Tables only draw the rows on screen, so a 2,000-row table opens in well under a second.
- Works offline. A service worker caches the app and IndexedDB keeps the notes. Edits made offline are sent on reconnect, and a reload while offline keeps them.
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
npm run dev:server  # New sync server (crates/nisaba-server) on port 8765, for the web client
npm run dev:web     # Web client on http://localhost:5173
npm run dev:sync    # Prototype sync server (apps/sync-server), for the desktop app
npm run dev:desktop # Tauri desktop app (prototype)
```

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

End-to-end tests for the web client build the server and the client, start the server in vault mode on a temporary folder, and drive headless browsers (Edge on Windows, Chrome elsewhere, then Playwright's Chromium; `BROWSER=<channel>` or `CHROME_PATH=<executable>` picks another). The checks are listed at the top of `apps/web/tests/run.ts`. CI runs them on Linux.

```bash
npm run test:web
```

## Project structure

```
nisaba/
  apps/
    desktop/       # Tauri + Svelte (local vault, Rust backend)
    web/           # Svelte web client on Loro (talks to crates/nisaba-server)
    sync-server/   # Prototype sync server (Yjs), used by the desktop app until Phase 3
  crates/
    nisaba-core/   # Rust core: parse, project, diff, index rows and queries, schemas, views (native and WebAssembly)
    nisaba-server/ # Rust sync server: Loro docs, SQLite per workspace, vault mode
  packages/
    core/          # Shared types (blocks, relations)
    ui/            # Shared Svelte components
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
- [Desktop troubleshooting](docs/desktop-troubleshooting.md) — Port 1420, WebView2, dev tips

## License

AGPL-3.0. See [LICENSE](LICENSE).
