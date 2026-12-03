# nisaba-core

The Rust library shared by the Nisaba server, the desktop app and the web client. It reads Markdown files into properties and body, writes them back out, diffs text line by line, finds links, tags and tasks, builds rows for the SQLite index, and holds the index's queries: full-text search, backlinks, and the SQL for saved views.

It is plain functions over strings. There are no CRDT types, no file or network I/O and no async. Each host applies the results to its own Loro documents and runs the SQL itself. See [docs/architecture.md](../../docs/architecture.md) for where it fits.

It builds natively and for `wasm32-unknown-unknown`. The `wasm` feature adds JavaScript bindings through `wasm-bindgen`.

```
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --target wasm32-unknown-unknown --features wasm
```

The web client builds the WebAssembly module and its JavaScript bindings with `npm run build:core` in `apps/web` (`apps/web/scripts/build-core.mjs`), which needs the `wasm-bindgen` CLI at the version in `Cargo.lock`. `tests/sqlite.rs` runs the SQL against real SQLite (rusqlite, bundled) with FTS5.

## API

| Function | Does |
|---|---|
| `parse(markdown) -> Parsed` | Splits a file into `props`, `body` and an optional `error`. |
| `project(&props, body) -> String` | Writes a file in the normalised style. |
| `line_diff(old, new) -> Vec<LineEdit>` | Line edits that turn `old` into `new` (patience diff). |
| `apply_line_diff(old, &edits) -> String` | Applies those edits. |
| `text_edits(old, new, unit) -> Vec<TextEdit>` | The same edits as offsets in UTF-8 bytes, chars or UTF-16 units. |
| `extract(&parsed) -> Extracted` | Wikilinks, tags, tasks and the title. |
| `index_rows(id, path, &parsed, &extracted) -> IndexRows` | Rows for the `records`, `props`, `links`, `tags` and `tasks` tables. |
| `SCHEMA_SQL`, `SCHEMA_VERSION` | `CREATE TABLE` statements for those tables and the FTS5 table `records_fts`, and their version. Hosts rebuild the index when the version changes. |
| `index::sql` | The statements that delete, insert and rename a record's rows. |
| `fts_query(text) -> Option<String>` | Turns what a user typed into an FTS5 query: each word as a prefix, all must match. |
| `query::{SEARCH_SQL, BACKLINKS_SQL, OUTLINKS_SQL}` | Search with snippets, links to a record and links from it. A link resolves to a record by file name, or by path with or without `.md`, ignoring case. |
| `parse_schema(&props) -> Option<Schema>` | Reads a `type: schema` file. |
| `parse_view(&props) -> Option<View>`, `parse_filter(text)` | Reads a `type: view` file and one filter line. |
| `view_sql(&view) -> SqlQuery` | The records a view shows, filtered and sorted, as SQL with parameters. |
| `new_id() -> String` | A new record id. |

All result types implement serde's `Serialize` and `Deserialize`.

### Values

`Props` is an `IndexMap<String, PropValue>` in file order. `PropValue` is one of `String`, `Int(i64)`, `Float(f64)`, `Bool`, `Null`, `List(Vec<PropValue>)` or `Yaml(String)`. Integers and floats are separate variants so that `3` stays `3` and `3.0` stays `3.0`. Dates are strings.

A value that is or contains a YAML mapping, such as `author: {name: Ana}`, is outside the data model. It is kept as `PropValue::Yaml` holding block YAML in the normalised style, so the data survives a round trip. Hosts can store the text as an opaque value.

In serialised form (JSON, or JavaScript objects from the bindings) values are plain strings, numbers, booleans, null and arrays, and `Yaml` is `{"$yaml": "..."}`. Integers beyond ±2^53 are written as floats there, since a JavaScript number cannot hold them.

### Errors

When frontmatter cannot be read (bad YAML, duplicate keys, a list instead of a map, too many alias expansions), `parse` returns no properties, the whole file as `body`, and `error` with a message and a line number. Nothing is lost, and projecting that result gives the same bytes back. Hosts should show the error and not apply the result to an existing document, since that would remove its properties.

### Line edits

`LineEdit { start_line, delete_lines, insert }` replaces `delete_lines` lines of the old text, starting at line `start_line` (counted from 0), with the `insert` lines. Each line keeps its `\n`, so joining `insert` gives the text to insert. Edits are sorted and never overlap or touch.

To apply them to a Loro text, go through them last to first, so earlier positions stay valid. For each, convert `start_line` to an offset in the current text, delete the characters of `delete_lines` lines and insert the joined lines. `text_edits` does this conversion: use `OffsetUnit::Chars` for Loro's Rust API and `OffsetUnit::Utf16` for `loro-crdt` in JavaScript. Loro's own `update_by_line` does the same job when a host just wants to replace the whole body. The diff here is for hosts that need to see the edits, for example to tell whether two people changed the same lines.

### Extraction

- Wikilinks: `[[target]]`, `[[target|alias]]`, `[[target#heading]]` and embeds `![[target]]`, with a 1-based body line, or with the property key for links inside property values. Links with an empty target, such as `[[#Heading]]`, are skipped.
- Tags: `#tag` at the start of a line or after whitespace, made of letters, digits, `_`, `-` and `/`, with at least one non-digit. Tags from the `tags` property are included with no line.
- Tasks: `- [ ]` and `- [x]` items, also with `*`, `+` or `1.`, at any indentation.
- Title: the text of the first `# ` heading.

Fenced code blocks and inline code spans are skipped. Indented code blocks are not detected, because list continuation lines look the same. Setext headings are not used for the title.

### Ids

`new_id()` returns 18 characters of lower-case Crockford base 32: 10 for the time in milliseconds, 8 for 40 random bits. Ids sort by creation time, and within one process they are strictly increasing, as with monotonic ULIDs. On `wasm32-unknown-unknown` the time comes from `Date.now()` and the random bits from `crypto.getRandomValues`.

## Projection rules

`project` writes:

1. Nothing but the body when there are no properties.
2. Otherwise `---`, one line per key, `---`, then the body. `id` comes first and the other keys follow in byte order.
3. Lists in block style, indented two spaces. Empty lists as `[]`, empty maps as `{}`.
4. Null as an empty value (`key:`), the way Obsidian writes it. Inside a list, null is `- null`.
5. Floats with a `.` or an exponent (`1.0`, `1e-7`), and `.inf`, `-.inf`, `.nan`.
6. Strings unquoted when that reads back as the same string, otherwise in double quotes with escapes. Quoted strings include anything a YAML 1.1 reader would take as a boolean, null or number (`yes`, `no`, `on`, `off`, `~`, `42`, `0x1F`, `1_000`, `12:30`), strings that start with a YAML indicator (`[[Alice]]`, `#tag`, `- item`, `&`, `*`, `!`, `|`, `>`, quotes), strings containing `: ` or ` #`, empty strings, strings with leading or trailing spaces, and strings with line breaks or control characters. Dates such as `2026-12-10` stay unquoted.
7. LF line endings. `parse` turns CRLF into LF and drops a leading byte order mark.

Comments in frontmatter, YAML tags (`!!str`) and anchors are not kept. Aliases are expanded.

For every value in the model, `parse(project(props, body))` gives back `props` and `body`, and projecting a file that `project` wrote gives the same bytes. There is one special case. If there are no properties and the body itself starts with valid frontmatter, `project` writes an empty `---`/`---` block first so the body survives. If the body starts with something shaped like frontmatter that is not valid YAML, it is written as is and reads back with the same body, but with `error` set.

## YAML parser

The crate uses [saphyr](https://github.com/saphyr-rs/saphyr) 0.4. It passes the YAML 1.2 test suite, is pure safe Rust, builds for WebAssembly, and caps alias expansion, so a frontmatter block built to expand exponentially fails with an error instead of using up memory. `serde_yaml` is deprecated and `serde_yml` has had soundness problems. `yaml-rust2` comes from the same authors and is only getting basic maintenance, and it has no alias limit.
