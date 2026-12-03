# Design principles

These were revised in December 2026 after a review of the March 2026 prototype and a set of spikes. The [decision log](#decision-log) records what changed and why. [Architecture](architecture.md) has the details.

## Goal

An Obsidian-style knowledge base you own, as easy to collaborate in as Notion, that you can host yourself.

The motivating case is a small team running a content pipeline: topics with a status, dates and owners, seen as a kanban board by one person and a calendar by another, edited by several people at once. See [the workflow](supported-workflows/multi-view-collaborative-pipeline.md).

## Principles

### Your notes are Markdown files you can open anywhere

The vault is a folder of standard `.md` files. Obsidian, VS Code, vim or an agent can open and edit it at any time, without an export step, and Nisaba merges their edits back in.

The app keeps more than the files: a CRDT document per file with its history, a manifest of ids and paths, and a search index. These live beside the vault. Losing them loses history, not notes. Rebuilding from the Markdown files gives a working vault with history starting over.

Web-only users own plain files too. The server keeps a current Markdown copy of every workspace, as a folder for self-hosters and a git mirror or download for hosted users.

### Round-trip rule

Nothing may exist in Nisaba that cannot be written to Markdown and read back:

```
Markdown → document → views → Markdown
```

If a feature cannot survive that cycle, it does not ship. This keeps Nisaba from turning into a database with a Markdown export.

### Standard Markdown, no custom dialect

The body is standard Markdown. Metadata is YAML frontmatter. Links are wikilinks `[[note]]`. No `((block refs))`, no `{{query}}`, no inline `key:: value`.

Inline HTML is part of standard Markdown and is allowed. Anything essential must still read as plain Markdown. Script-driven HTML blocks show as code in other editors, and that is acceptable for extras.

### One file is one record

A file is the unit for identity, sync, views and history. A topic is one file and one card. Nisaba does not store IDs for parts of a file.

### Metadata lives in frontmatter

Typed properties (status, owner, dates, relations) live in frontmatter only. The body is content. Values use formats Obsidian also reads, so the files keep their meaning in other tools.

### Every change takes the same path

Typing, a kanban drag, a property form, an agent editing a file and a git pull all become edits to the same document. No feature gets a side door.

### Works fully offline

Both the desktop app and the browser work without a connection, for days if needed. The server is where collaborators meet, not the only copy.

### If there is no problem, don't make it a problem

When changes merge cleanly, merge them without asking. Show a light, dismissible notice only when two people changed the same thing. Never block, never create conflict copies for ordinary edits, never ask the user to pick a version.

History is the safety net. It is shared across devices, kept for a long time, shows who changed what and when, and can restore one paragraph or one property without touching the rest.

### Edits beat deletes

If a file was deleted on one device and edited on another, the edited file comes back. Losing work is worse than a stray note.

### Agents are authors

An agent editing files is treated like a person editing files: its edits merge the same way, show in history under its name and can be undone. Agents get scoped access through MCP tokens. In the hosted version, agents run on the user's machine, not on the server.

### Self-hosted and hosted run the same code

The server is one binary. A self-hosted workspace and a hosted one are the same directory format, so moving between them is copying a folder.

### UI first, scripting optional

Regular users work through the UI: views, filters, forms. Power users can query the index with SQL and use MCP. Nobody needs an API for normal work.

## Data model

### Files

```
vault/
  why-i-still-use-notion.md
  g2i.md
  people/theo.md
  .nisaba/
    schemas/topic.md
    views/pipeline.md
```

### A record

```yaml
---
id: 01JTOPIC0001
type: topic
status: in progress
release_date: 2026-12-10
owner: "[[Theo]]"
sponsors:
  - "[[G2I]]"
tags:
  - ai
---
# Why I still use Notion

Free-form notes, checklists, links.
```

`id` is generated when the file is created and never changes. Renames and moves keep it.

### Schemas

Schemas are optional Markdown files under `.nisaba/schemas/`. They give properties types for forms and views. Regular users get them from templates. The format, property types and versioning are described in [Architecture](architecture.md#schemas-and-views).

Schemas carry a `version` field so migrations can be traced.

## Decision log

### December 2026 rebuild

| Decision | Rationale |
|---|---|
| **One file is one record; drop `block_ids`** | Positional block IDs in frontmatter shift whenever someone inserts a line, break under concurrent edits, and no external editor or agent maintains them. The pipeline workflow never needs anything smaller than a file. |
| **Stable `id` in frontmatter** | The path is not a stable identity: renames forked documents, and two `untitled.md` files merged into one. A frontmatter id survives renames done in Explorer, git or by agents. A server-side mapping would not. |
| **Properties as a map in the CRDT, written out as frontmatter** | Frontmatter stored as text merges character by character, which can produce `status: recordedin progress`. A map merges per key, and list properties merge per value. YAML comments in frontmatter are lost. |
| **CRDT state as the live editing state, Markdown as its projection** | Offline editing and merging need a common ancestor, which a plain file does not have. The files stay the portable, editable form, and edits to them merge back. This replaces "Markdown is the sole source of truth; everything is derived". |
| **Loro instead of Yjs** | History with authors and real timestamps per change is built in, and the same Rust code runs on the server and in the browser. Tested in `spikes/loro-offline` and `spikes/loro-sync`. Yjs stays the fallback. |
| **Rust for core and server, one implementation** | The browser has to parse and index offline, so the core must run in WebAssembly too. The prototype had the indexer twice, and the copies drifted. Go was evaluated for a full rewrite and rejected because of its WebAssembly output and young CRDT libraries. |
| **Tauri kept, Electron as fallback** | Benchmarked on CachyOS: WebKitGTK matched Chromium for typing and scrolling. Confirm on Ubuntu 24.04 with Intel graphics. |
| **Desktop runs the server locally** | One write path, and the window shell stays thin and replaceable. |
| **Line-level import of external edits** | Character-level diffing mangled two concurrent rewrites of one sentence. |
| **Silent merge, notices for same-field conflicts, history as the safety net** | Based on research into Google Docs, Notion, Obsidian Sync, Figma, Linear, Bear and Ink & Switch's Patchwork. Users dislike interruptions and conflict copies. They also dislike silent damage, which good history fixes. |
| **Edits beat deletes** | Tested in `spikes/loro-sync`. |
| **One SQLite file per workspace on the server** | Isolation by file, export by copying, same code for self-hosted and hosted. A small Postgres holds accounts and billing for the hosted version. |
| **Markdown copy on the server always on** | Users who only use the web client should own plain files too. This was optional in the original design. |
| **MCP before built-in agents** | Users of comparable tools value bringing their own agent most. Anytype, Outline and Notion ship official MCP servers. |
| **Sandboxed iframes for script HTML; plugins later** | Sanitise inline HTML. Scripts run in an iframe with no same-origin access. Plugins wait until the data model is stable, because a plugin API freezes what is under it. Obsidian's experience shows a sandbox cannot be added later. |
| **List properties keep their order** | Lists were sets in the document and were written sorted, so `authors: [Smith, Adams]` became `[Adams, Smith]` on the next write, and files did not stay as people wrote them. Each value now has a position key (fractional indexing) next to its on/off flag, so values still merge one by one and the list keeps its order. Documents from before read sorted, as they did, and get positions only when edited. See [Architecture](architecture.md#list-order). |
| **Saved views in Nisaba's own format, version 1** | A view is a `.md` file in `.nisaba/views/` with `type: view` and `nisaba_view: 1`, one setting per top-level key so different settings merge. `columns` and `sort` are ordered YAML lists. `filter` is a tree of `all`/`any`/`not` groups with readable conditions such as `status != done`, stored as one value. The format is not tied to Obsidian Bases; a `.base` converter can come later. Replaces the provisional format modelled on Bases, which is still read and is rewritten on the next save. See [Architecture](architecture.md#schemas-and-views). |
| **MCP reads from a replica on the server, writes through the workspace** | The workspace actor keeps only recently used docs in memory and has no index, so the MCP endpoint has its own client of the workspace, like the vault bridge, with every doc and an in-memory index built by the core. Its edits are updates through the actor like anyone's, so every merge rule applies and there is still one write path. Agent tokens are per agent, read or write, optionally limited to a folder, and only work on `/mcp`; the database keeps their SHA-256, not the token. |
| **Frontmatter keys keep their order** | The file was written with `id` first and the other keys sorted, so opening a vault rewrote notes whose keys were in another order, and git showed a diff for files nobody edited. Each key now has a position in a `keys` map, using the same scheme as list order, and the file is written in that order with `id` first. Documents from before have no positions and read sorted, as they were written. See [Architecture](architecture.md#writing-the-file). |

### Kept from March 2026

| Decision | Rationale |
|---|---|
| **AGPL-3.0** | Hosted forks must share source. Self-hosting stays free. |
| **Svelte** | Smaller bundle, no virtual DOM. Plugins will run in iframes and workers, so the framework choice does not leak into the plugin API. |
| **CodeMirror** | Markdown-first. ProseMirror-style editors treat Markdown as an export format. |
| **Frontmatter only for metadata** | Keeps the body as content and the round trip unambiguous. |
| **UI first; SQL and MCP for power users** | No custom query language. |
| **SQLite for the local index** | Zero config, fast, rebuildable. |
| **Self-hosted auth by default** | Users in the server database. OAuth optional for teams. |

### Superseded

| Decision | Replaced by |
|---|---|
| Markdown is the sole source of truth; everything is derived | CRDT document as live state, Markdown as its projection, external edits merged back |
| Positional `block_ids` in frontmatter | One file is one record |
| Yjs | Loro |
| Yjs state as one blob per document, saved after every update | Update log per workspace with compaction and history |
| Merge external edits through an in-app confirm view | Automatic line-level merge, notices only for same-field conflicts |
| Schemas under `vault/schemas/{core,plugin,userdefined}/` | `.nisaba/schemas/`. Plugin schemas wait for the plugin system. |
| Git as the backup mechanism | Server-side history, plus the always-on Markdown copy, which can be a git mirror |
| List properties as sets, written sorted | Lists that keep their order, with a position per value |
| Saved views modelled on Obsidian Bases (provisional): `filters`, `order` and `sort` as text | Nisaba's own view format, version 1 |

## Options considered

### File-based or block-based

File-based tools such as Obsidian are simple, portable and work with git, but they are weak at querying things inside notes. Block-based tools such as Logseq and Notion query well, but tend to put block IDs into files or move data into a database. Logseq moved to a database after years of sync data-loss reports with files.

Chosen: file-based, with one file per record. Relational views work on files and their properties.

### Merge experience after offline work

- **Auto-merge, then review.** Chosen, with notices only where two people touched the same thing.
- **Offline work as a branch reviewed before merging**, as in Ink & Switch's Upwelling. Too heavy for text, and its authors said so too. It may come back as optional private drafts.
- **Conflict copies** (Dropbox, Bear) and **pick-a-version dialogs** (iCloud apps). Users dislike both.

### Tauri or Electron

Tauri uses the system webview: WebView2 on Windows, WebKit on macOS, WebKitGTK on Linux. Electron ships Chromium everywhere. The Linux benchmark found WebKitGTK good enough on a recent distro. Electron remains the fallback if older distros or Intel graphics show problems, or if plugins need Chromium's stronger isolation.
