# Multi-View Collaborative Pipeline

**Source:** [Inspiration-theo.md](../../Inspiration-theo.md) — transcript of Theo (t3.gg) describing his Notion-based content pipeline.

## Workflow Summary

Different people use different views to interact with the same underlying data. One shared dataset; many role-specific interfaces. Real-time collaboration across all views.

## Core Principle

> "The only view I go through is here where I drag a thing from to stream to recorded. My team runs the rest. I am the only one who uses this view. Everyone else hops between the main calendar and the board for the different types of work that they are doing. And that type of flexibility combined with collaboration is magical."

## Workflow Elements

### 1. Same Data, Different Views

| Role | Primary View | What they do |
|------|--------------|--------------|
| Creator | Kanban (status columns) | Drag topics from "to stream" → "recorded" |
| Editor | Board | Manage where things are; see assignments |
| Team | Calendar + Board | Schedule, plan, track by date |

All views operate on the same underlying items (topics, brands, dates, assignments). No duplicate data; no sync between separate systems.

### 2. Data Model

**Entities:**
- **Topics** — content ideas, each with status, dates, owner, channel
- **Brands** — sponsors; linked to topics for ad placement
- **Relations** — topics ↔ brands (many-to-many)

**Structured properties:**
- Status (to stream, recorded, in progress, etc.)
- Release date
- Recording date
- Owner (assignee)
- Channel

**Flexible body:**
- Free-form notes
- To-do lists
- Thumbnail ideas
- Links, screenshots, embedded images

> "Up here we have structure and down here we have flexibility for everything else."

### 3. View Types

- **Kanban** — status columns; drag-and-drop between states
- **Calendar** — configurable date field (release date, recording date, etc.)
- **Board** — similar to kanban; different grouping or layout per role
- **Table** — properties visible; relations to brands

### 4. Automations on Status Change

When a topic moves to "recorded":
- Auto-assign to editor
- Auto-set recording date to today
- Enables downstream workflows (file uploads, folder labeling)

### 5. Real-Time Collaboration

- Multiple people in the same database
- Same page open at the same time
- Edits, moves, changes visible to all immediately
- Essential for team coordination

## Nisaba Alignment

| Workflow need | Nisaba capability |
|---------------|-------------------|
| Same data, different views | SQLite index derived from Markdown; views (table, kanban, calendar) query same index |
| Relations (topics ↔ brands) | Wikilinks, frontmatter relations; indexed in SQLite |
| Structured + flexible | Frontmatter for properties; Markdown body for free-form content |
| Real-time collaboration | Yjs CRDT, sync server, web client |
| Kanban, calendar views | Architecture: "Possible views: tables, kanban, calendar, graph" |
| Role-specific views | Per-user view preferences; same query layer, different filters/grouping |

## Implementation Status

| Requirement | Status |
|-------------|--------|
| View persistence per user | Implemented: `vault/.nisaba/views.json` stores viewType, columns, groupBy, dateProperty |
| Table view with dynamic columns | Implemented |
| Kanban view with drag-and-drop | Implemented |
| Calendar view with configurable date field | Implemented |
| Inline property editing | Implemented (double-click cell in table) |
| User-defined property schemas | Implemented: `vault/schemas/{core,plugin,userdefined}/` |
| Status-change automations | Not in MVP; future/plugin |
| Multi-entity relations | Wikilinks and frontmatter; many-to-many via array of `[[links]]` |

## Design Takeaway

The workflow is not "one tool for everyone." It is **one dataset, many views**. Nisaba's Markdown-first, index-derived architecture supports this: the vault is the dataset; views are different lenses on the same index. Collaboration (Yjs) ensures everyone sees the same state.
