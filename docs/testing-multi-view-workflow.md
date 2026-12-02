# Testing the Multi-View Workflow

How to test the table, kanban, and calendar views with user-defined properties.

## Prerequisites

1. **Desktop app** — Run `npm run dev:desktop` or `npm run dev:desktop:direct`
2. **Open a vault** — Use a folder with Markdown files (or create one)

## 1. Create test data

Create notes with frontmatter that matches a schema. The vault will auto-create `vault/schemas/core/` with built-in schemas (task, topic, project, person) on first index.

### Example: topic (content pipeline)

Create `vault/Video Idea.md`:

```markdown
---
type: topic
status: to stream
release_date: 2026-03-15
recording_date: 
channel: main
---
# Stop telling me to use Obsidian

Notes for the video...
```

Create `vault/Another Topic.md`:

```markdown
---
type: topic
status: recorded
release_date: 2026-03-20
recording_date: 2026-03-10
channel: stream
---
# Why Notion costs $1000/year

Recorded yesterday.
```

### Example: task

Create `vault/Fix login bug.md`:

```markdown
---
type: task
status: open
due: 2026-03-12
---
# Fix login bug

- [ ] Reproduce
- [ ] Fix
```

## 2. Open the Blocks view

1. Open the vault
2. Click **Blocks** in the sidebar (next to Notes, Links)
3. Use the type filter: select **topic** or **task** to see only those

## 3. Switch view types

In the Blocks toolbar:

- **Table** — Columns: Type, Content, status, due/release_date, File
- **Kanban** — Cards grouped by status (to stream, recorded, etc.)
- **Calendar** — Items placed by date (release_date, recording_date, or due)

## 4. Test interactions

### Table view

- **Double-click** a property cell (e.g. status, due) to edit inline
- Press **Enter** to save, **Escape** to cancel
- Changes write back to the file’s frontmatter and re-index

### Kanban view

- **Drag** a card from one column to another (e.g. "to stream" → "recorded")
- The file’s `status` (or `groupBy` property) updates
- Requires a `groupBy` property with options (e.g. status from schema)

### Calendar view

- Items appear on the date from the configured `dateProperty` (e.g. `release_date`)
- **Click** an event to open the note

## 5. View config persistence

View settings (table/kanban/calendar, columns, groupBy, dateProperty) are stored in `vault/.nisaba/views.json`. They persist across sessions.

## 6. Schemas

Core schemas live in `vault/schemas/core/`:

- `task.md` — status, assignee, due, priority
- `topic.md` — status, release_date, recording_date, channel, owner
- `project.md` — status, owner, start_date, end_date
- `person.md` — email, role

Edit these or add `vault/schemas/userdefined/` for custom types. Precedence: userdefined > plugin > core.

## Troubleshooting

- **No blocks shown** — Ensure notes have `type:` in frontmatter (e.g. `type: topic`)
- **Kanban empty columns** — Set type filter to a type that has the `groupBy` property (e.g. topic for status)
- **Calendar empty** — Notes need a date in the configured `dateProperty` (e.g. `release_date: 2026-03-15`)
