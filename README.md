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

Planning a rebuild (December 2026). The code in `apps/` and `packages/` is the March 2026 prototype described below. Its sync layer and data model are being replaced; see [Architecture](docs/architecture.md) and [Roadmap](docs/roadmap.md). The prototype's sync is unreliable (see the architecture doc), so keep backups of anything you put in it.

## Prototype features

- **Desktop (Tauri):** Open a vault folder, tree file list, Markdown editor (raw/edit/split/read), Blocks and Links views, rename and create notes. Sync indicator for unsynced files. File watcher and close handler.
- **Web:** Connect to sync server, tree file list, Notes/Blocks/Links tabs, editor with real-time sync. No local vault — data from server.
- **Sync server:** Yjs WebSocket, SQLite persistence. `GET/PUT /api/files`. CORS for web client.
- **Relationships:** Wikilink autocomplete, frontmatter relations, Links view (outbound + backlinks).

## Core Principles

- **Files you own.** Notes are standard `.md` files that any editor can open, with no export step. Edits made outside Nisaba merge back in.
- **Round-trip rule.** Markdown → document → views → Markdown. Nothing exists that can't survive that cycle.
- **No custom Markdown dialect.** Standard Markdown body, YAML frontmatter, wikilinks.
- **Offline first.** Desktop and browser work without a connection and merge on reconnect.
- **UI first.** Regular users work through the UI. SQL and MCP are there for power users.

## Development

```bash
npm install
npm run dev:sync    # Sync server (run first for collaboration)
npm run dev:desktop # Tauri desktop app
npm run dev:web     # Web client
```

Run the sync server before desktop or web if you want real-time collaboration.

## Project structure

```
nisaba/
  apps/
    desktop/       # Tauri + Svelte (local vault, Rust backend)
    web/           # Svelte (connects to sync server)
    sync-server/   # Rust, Axum, WebSocket (CRDT sync)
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
