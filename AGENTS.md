# Nisaba — Agent Context

This file orients AI agents working on Nisaba. Read it at the start of a session.

## Project Summary

**Nisaba** is a local-first, Markdown-native knowledge base. It combines Obsidian-style file ownership with Notion-style collaboration and relational views. Self-hostable, no vendor lock-in.

**Current state:** Rebuild in progress (December 2026). Phases 1 to 4 are done: `crates/nisaba-core` (shared Rust core, native and WebAssembly), `crates/nisaba-server` (Loro sync server, vault mode, upstream sync), `apps/web` (web client) and `apps/desktop` (Tauri window running the server locally), with merge notices, "changes since you were last here" and a history view. Phase 5 has started: the server has an MCP endpoint at `/mcp` with scoped agent tokens. The March 2026 prototype has been removed. `spikes/` holds the tests behind the design. See [docs/roadmap.md](docs/roadmap.md).

## Key Constraints

- **Files you own:** The vault is standard `.md` files that any editor can open and edit. Each file has a Loro CRDT document with its live state and history; the file is written from it, and external edits merge back line by line.
- **One file is one record.** Stable `id` in frontmatter. No `block_ids`.
- **One write path.** Every change goes through the document. No REST content writes.
- **Offline first** on desktop and in the browser. Merge silently; notices only when two people changed the same thing; history is the safety net.
- **No custom Markdown dialect.** Standard Markdown body, YAML frontmatter, wikilinks.

## Documentation Map

| Document | Use when |
|----------|----------|
| [README.md](README.md) | Project overview, principles |
| [docs/architecture.md](docs/architecture.md) | Components, tech stack, data flow, deployment |
| [docs/design-principles.md](docs/design-principles.md) | Philosophy, design rules, decision log |
| [docs/roadmap.md](docs/roadmap.md) | MVP scope, future work |

## When to Use .agent Files

The `.agent/` folder contains project-specific guidance. **Read and apply** these when the task matches:

### [.agent/Signs_of_AI_writing.md](.agent/Signs_of_AI_writing.md)

**Use when:** Writing significant text — docs, README, comments, user-facing copy, commit messages, or any prose.

**What it does:** Lists patterns to avoid (AI puffery, vague attribution, promotional language, certain vocabulary). Prefer simple words, concrete facts, neutral tone.

### [.agent/Uncodixfy.md](.agent/Uncodixfy.md)

**Use when:** Building UI — editor layout, views (tables, kanban, calendar), dashboards, settings screens, web client, or any visual interface.

**What it does:** Bans generic AI UI (soft gradients, floating panels, oversized corners, hero sections in dashboards). Defines "normal" UI standards (Linear, Raycast, Stripe, GitHub style). Includes color palettes. Read before designing or implementing UI.

## Tech Stack

See [docs/architecture.md](docs/architecture.md). Core: one Rust library, built native and as WebAssembly. CRDT: Loro. Server: Rust, Axum, SQLite per workspace. Web: Svelte 5, CodeMirror 6, loro-codemirror. Desktop: Tauri 2 running the server locally (Electron as fallback).

## Quick Reference

- Index is disposable. Losing CRDT state loses history, not notes.
- Round-trip rule: Markdown → document → views → Markdown. No data that can't survive that cycle.
- UI-first; scripting optional. Regular users need no APIs.
- Writing? Apply `.agent/Signs_of_AI_writing.md`. UI? Apply `.agent/Uncodixfy.md`.
