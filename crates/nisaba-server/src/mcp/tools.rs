//! The MCP tools: their descriptions for the agent, and what each one does
//! on the replica. Reads answer at once; writes edit the replica's docs,
//! send the updates and answer once the workspace has acked them.

use loro::{LoroDoc, VersionVector};
use nisaba_core::{
    normalize_newlines, parse, parse_filter, view_sql, FilterNode, PropValue, Props, SortKey, View,
};
use serde_json::{json, Map, Value};

use super::access::{self, in_shared_dir, Access};
use super::replica::{commit, Done, Outcome, Replica, ToolResult};
use crate::docmodel;
use crate::manifest;
use crate::protocol::MANIFEST_ID;

const WRITE_TOOLS: &[&str] = &[
    "create_note",
    "update_note",
    "edit_note",
    "set_properties",
    "move_note",
    "delete_note",
];

pub fn is_tool(name: &str) -> bool {
    definitions(&Access::owner())
        .iter()
        .any(|d| d["name"] == name)
}

fn target_schema(extra: Value, required: &[&str]) -> Value {
    let mut props = json!({
        "path": {"type": "string", "description": "Path of the note in the vault, such as projects/Plan.md."},
        "id": {"type": "string", "description": "The note's id, from its frontmatter. Use instead of path."},
    });
    if let (Some(p), Value::Object(e)) = (props.as_object_mut(), extra) {
        p.extend(e);
    }
    json!({"type": "object", "properties": props, "required": required})
}

/// The tools `who` may use, for `tools/list`. Write tools are left out for
/// a read-only token.
pub fn definitions(who: &Access) -> Vec<Value> {
    let mut tools = vec![
        json!({
            "name": "list_notes",
            "description": "List notes in the vault by path, with their ids and titles, sorted by path. Schemas and saved views in .nisaba/ are left out unless folder is .nisaba/.",
            "inputSchema": {"type": "object", "properties": {
                "folder": {"type": "string", "description": "Only notes under this folder, such as projects/."},
                "limit": {"type": "integer", "minimum": 1, "maximum": 1000, "default": 200},
            }},
            "annotations": {"readOnlyHint": true},
        }),
        json!({
            "name": "read_note",
            "description": "Read one note: the whole Markdown file, YAML frontmatter included, as Nisaba writes it to disk.",
            "inputSchema": target_schema(json!({}), &[]),
            "annotations": {"readOnlyHint": true},
        }),
        json!({
            "name": "search",
            "description": "Full-text search over file names, titles and note text. Every word must appear; words match as prefixes. Results come best match first, with a snippet where matches are marked **like this**.",
            "inputSchema": {"type": "object", "properties": {
                "query": {"type": "string", "description": "Words to look for."},
                "limit": {"type": "integer", "minimum": 1, "maximum": 200, "default": 20},
            }, "required": ["query"]},
            "annotations": {"readOnlyHint": true},
        }),
        json!({
            "name": "query_notes",
            "description": "Find notes by their frontmatter properties, like a saved view in Nisaba. Returns each note's path, id, title and properties. Notes in .nisaba/ are never included.",
            "inputSchema": {"type": "object", "properties": {
                "filter": {
                    "description": "Conditions as text, such as `type == topic and status != done` or `priority >= 3 or owner is empty` (and binds tighter than or). Operators: ==, !=, >, >=, <, <=, contains, !contains, is empty, is not empty. Numbers compare as numbers, other values as text, so ISO dates compare in date order. On a list property, == matches any item. Quote values that contain the words and or or. Besides frontmatter keys you can use file.name, file.path, file.folder and file.tags. For nesting, pass a group object instead: {\"all\": [...]}, {\"any\": [...]} or {\"not\": [...]}, whose items are condition strings or groups.",
                    "oneOf": [{"type": "string"}, {"type": "object"}, {"type": "array"}],
                },
                "sort": {
                    "description": "Sort keys, first one first, such as `release_date desc, file.name`. A list of strings works too.",
                    "oneOf": [{"type": "string"}, {"type": "array", "items": {"type": "string"}}],
                },
                "limit": {"type": "integer", "minimum": 1, "maximum": 1000, "default": 100},
            }},
            "annotations": {"readOnlyHint": true},
        }),
        json!({
            "name": "backlinks",
            "description": "Notes that link to this note with a [[wikilink]], in their text or in a property.",
            "inputSchema": target_schema(json!({}), &[]),
            "annotations": {"readOnlyHint": true},
        }),
    ];
    if !who.write {
        return tools;
    }
    tools.extend([
        json!({
            "name": "create_note",
            "description": "Create a new note. content is the whole Markdown file; YAML frontmatter is optional. Nisaba gives the note its id, so leave id out. Fails if a note already exists at the path.",
            "inputSchema": {"type": "object", "properties": {
                "path": {"type": "string", "description": "Where the note goes, such as projects/Plan.md. .md is added if missing."},
                "content": {"type": "string", "description": "The Markdown file, such as ---\\nstatus: draft\\n---\\n# Plan\\n"},
            }, "required": ["path"]},
        }),
        json!({
            "name": "update_note",
            "description": "Replace a whole note with new Markdown, frontmatter included. Properties left out of the new frontmatter are removed, except id. Only the lines that differ are changed, so edits others make meanwhile to other lines are kept. To change a few lines prefer edit_note; to change properties prefer set_properties.",
            "inputSchema": target_schema(json!({
                "content": {"type": "string", "description": "The complete new Markdown file."},
            }), &["content"]),
            "annotations": {"destructiveHint": true},
        }),
        json!({
            "name": "edit_note",
            "description": "Replace one exact piece of a note's text (the body, after the frontmatter) with new text. old_text must occur exactly once; include surrounding words if it is not unique. Use new_text \"\" to delete. Use set_properties for frontmatter.",
            "inputSchema": target_schema(json!({
                "old_text": {"type": "string", "description": "Text to replace, copied exactly from read_note."},
                "new_text": {"type": "string", "description": "Text to put in its place."},
            }), &["old_text", "new_text"]),
        }),
        json!({
            "name": "set_properties",
            "description": "Set or remove frontmatter properties of a note. Values may be strings, numbers, booleans, null or lists of those; a list becomes a YAML list. Dates are strings such as 2026-12-10. Other properties stay as they are. The id cannot be changed.",
            "inputSchema": target_schema(json!({
                "set": {"type": "object", "description": "Properties to set, such as {\"status\": \"done\", \"tags\": [\"ai\", \"tooling\"]}."},
                "remove": {"type": "array", "items": {"type": "string"}, "description": "Names of properties to remove."},
            }), &[]),
        }),
        json!({
            "name": "move_note",
            "description": "Move or rename a note. The id stays the same, so links by id keep working; [[wikilinks]] by name are not rewritten.",
            "inputSchema": target_schema(json!({
                "new_path": {"type": "string", "description": "The new path, such as archive/Plan.md."},
            }), &["new_path"]),
        }),
        json!({
            "name": "delete_note",
            "description": "Delete a note. Its history is kept, and if someone edits it on another device while the delete is under way, the note comes back.",
            "inputSchema": target_schema(json!({}), &[]),
            "annotations": {"destructiveHint": true},
        }),
    ]);
    tools
}

// ---- arguments ---------------------------------------------------------------

fn opt_str<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("{key} must be a string.")),
    }
}

fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    opt_str(args, key)?.ok_or_else(|| format!("{key} is required."))
}

fn limit(args: &Value, default: usize, max: usize) -> Result<usize, String> {
    match args.get("limit") {
        None | Some(Value::Null) => Ok(default),
        Some(v) => match v.as_u64() {
            Some(n) if n >= 1 => Ok((n as usize).min(max)),
            _ => Err("limit must be a whole number of at least 1.".into()),
        },
    }
}

/// A filter given as text: conditions joined by `and` and `or`, `and`
/// binding tighter. Words inside quotes are part of a value.
fn text_filter(text: &str) -> Result<FilterNode, String> {
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in text.chars() {
        match quote {
            Some(q) if c == q => {
                quote = None;
                cur.push(c);
            }
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                cur.push(c);
            }
            None if c.is_whitespace() => {
                if !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(c),
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    let mut any: Vec<FilterNode> = Vec::new();
    let mut all: Vec<FilterNode> = Vec::new();
    let mut cond: Vec<String> = Vec::new();
    let close = |cond: &mut Vec<String>, all: &mut Vec<FilterNode>| -> Result<(), String> {
        if cond.is_empty() {
            return Err(format!(
                "filter {text:?} has an and or or with nothing on one side"
            ));
        }
        all.push(FilterNode::Cond(parse_filter(&cond.join(" "))?));
        cond.clear();
        Ok(())
    };
    for w in words {
        let lower = w.to_ascii_lowercase();
        if lower == "and" || lower == "&&" {
            close(&mut cond, &mut all)?;
        } else if lower == "or" || lower == "||" {
            close(&mut cond, &mut all)?;
            any.push(group(std::mem::take(&mut all), FilterNode::All));
        } else {
            cond.push(w);
        }
    }
    if cond.is_empty() && all.is_empty() && any.is_empty() {
        return Ok(FilterNode::default());
    }
    close(&mut cond, &mut all)?;
    any.push(group(all, FilterNode::All));
    Ok(group(any, FilterNode::Any))
}

/// One item stays itself; more become a group.
fn group(mut items: Vec<FilterNode>, make: fn(Vec<FilterNode>) -> FilterNode) -> FilterNode {
    if items.len() == 1 {
        items.pop().expect("one item")
    } else {
        make(items)
    }
}

fn json_filter(v: &Value) -> Result<FilterNode, String> {
    match v {
        Value::Null => Ok(FilterNode::default()),
        Value::String(s) => text_filter(s),
        Value::Array(items) => Ok(FilterNode::All(
            items.iter().map(json_filter).collect::<Result<_, _>>()?,
        )),
        Value::Object(m) if m.len() == 1 => {
            let (key, v) = m.iter().next().expect("one entry");
            let items = match v {
                Value::Array(items) => items.iter().map(json_filter).collect::<Result<_, _>>()?,
                other => vec![json_filter(other)?],
            };
            match key.as_str() {
                "all" => Ok(FilterNode::All(items)),
                "any" => Ok(FilterNode::Any(items)),
                "not" => Ok(FilterNode::Not(items)),
                other => Err(format!(
                    "unknown filter group {other:?}: use all, any or not"
                )),
            }
        }
        _ => Err("filter must be text, a list, or one of {\"all\": [...]}, {\"any\": [...]}, {\"not\": [...]}.".into()),
    }
}

fn sort_keys(v: Option<&Value>) -> Result<Vec<SortKey>, String> {
    let items: Vec<String> = match v {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::String(s)) => s.split(',').map(str::to_string).collect(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| {
                x.as_str()
                    .map(str::to_string)
                    .ok_or("sort items must be strings.")
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("sort must be text or a list of strings.".into()),
    };
    let mut keys = Vec::new();
    for item in items {
        let mut words: Vec<&str> = item.split_whitespace().collect();
        let descending = match words.last().map(|w| w.to_ascii_lowercase()) {
            Some(w) if w == "desc" => {
                words.pop();
                true
            }
            Some(w) if w == "asc" => {
                words.pop();
                false
            }
            _ => false,
        };
        if !words.is_empty() {
            keys.push(SortKey {
                property: words.join(" "),
                descending,
            });
        }
    }
    Ok(keys)
}

fn props_json(props: &Props) -> Value {
    let mut out = Map::new();
    for (k, v) in props {
        if k != "id" {
            out.insert(k.clone(), serde_json::to_value(v).unwrap_or(Value::Null));
        }
    }
    Value::Object(out)
}

// ---- the tools -----------------------------------------------------------------

impl Replica {
    pub(super) fn call(&mut self, who: &Access, tool: &str, args: &Value) -> Outcome {
        if WRITE_TOOLS.contains(&tool) && !who.write {
            return Outcome::Now(Err(
                "This token can only read notes. Ask the vault's owner for a token with write access."
                    .into(),
            ));
        }
        let later = |r: Result<Done, String>| match r {
            Ok(d) => Outcome::Later(d),
            Err(e) => Outcome::Now(Err(e)),
        };
        match tool {
            "list_notes" => Outcome::Now(self.list_notes(who, args)),
            "read_note" => Outcome::Now(self.read_note(who, args)),
            "search" => Outcome::Now(self.search(who, args)),
            "query_notes" => Outcome::Now(self.query_notes(who, args)),
            "backlinks" => Outcome::Now(self.backlinks(who, args)),
            "create_note" => later(self.create_note(who, args)),
            "update_note" => later(self.update_note(who, args)),
            "edit_note" => later(self.edit_note(who, args)),
            "set_properties" => later(self.set_properties(who, args)),
            "move_note" => later(self.move_note(who, args)),
            "delete_note" => later(self.delete_note(who, args)),
            other => Outcome::Now(Err(format!("There is no tool named {other}."))),
        }
    }

    /// Whether a note at `path` shows in lists and search results. `.nisaba/`
    /// holds schemas and views, which only show when asked for.
    fn listed(&self, who: &Access, path: &str, folder: &str) -> bool {
        let shared_ok = in_shared_dir(folder) || who.folder.as_deref().is_some_and(in_shared_dir);
        who.sees(path) && path.starts_with(folder) && (shared_ok || !in_shared_dir(path))
    }

    /// The live note `args` names by `id` or `path`, as (id, path). A note
    /// outside the token's folder is reported as not there.
    fn target(&self, who: &Access, args: &Value) -> Result<(String, String), String> {
        let live = |id: &str| {
            self.entries
                .get(id)
                .and_then(|e| e.live_path())
                .map(str::to_string)
        };
        let found = if let Some(id) = opt_str(args, "id")? {
            match live(id) {
                Some(p) if who.sees(&p) => (id.to_string(), p),
                _ => return Err(format!("No note has the id {id}.")),
            }
        } else {
            let given =
                req_str(args, "path").map_err(|_| "Give the note's path or id.".to_string())?;
            let want = access::normalise_path(given).unwrap_or_else(|_| given.trim().to_string());
            let exact = self
                .entries
                .iter()
                .find(|(_, e)| e.live_path() == Some(want.as_str()));
            let hit = match exact {
                Some((id, _)) => Some(id.clone()),
                None => {
                    let lower = want.to_lowercase();
                    let mut same: Vec<&String> = self
                        .entries
                        .iter()
                        .filter(|(_, e)| e.live_path().is_some_and(|p| p.to_lowercase() == lower))
                        .map(|(id, _)| id)
                        .collect();
                    (same.len() == 1).then(|| same.remove(0).clone())
                }
            };
            match hit.and_then(|id| live(&id).map(|p| (id, p))) {
                Some((id, p)) if who.sees(&p) => (id, p),
                _ => {
                    return Err(format!(
                        "No note at {want}. list_notes or search shows what exists."
                    ))
                }
            }
        };
        if self.doc(&found.0).is_none() {
            return Err(format!(
                "The note {} has no content on the server yet.",
                found.1
            ));
        }
        Ok(found)
    }

    /// A path this caller may write a note at.
    fn check_write(&self, who: &Access, path: &str) -> Result<(), String> {
        if !who.sees(path) {
            let f = who.folder.as_deref().unwrap_or("");
            return Err(format!(
                "This token can only change notes under {f}; {path} is outside it."
            ));
        }
        Ok(())
    }

    /// The id of another live note at `path` (compared without case, as
    /// Windows and macOS do).
    fn taken(&self, path: &str, except: Option<&str>) -> Option<String> {
        let lower = path.to_lowercase();
        self.entries
            .iter()
            .find(|(id, e)| {
                Some(id.as_str()) != except
                    && e.live_path().is_some_and(|p| p.to_lowercase() == lower)
            })
            .map(|(id, _)| id.clone())
    }

    fn list_notes(&mut self, who: &Access, args: &Value) -> ToolResult {
        let folder = match opt_str(args, "folder")? {
            Some(f) => access::normalise_folder(f)?.unwrap_or_default(),
            None => String::new(),
        };
        let max = limit(args, 200, 1000)?;
        let mut notes: Vec<(String, String)> = self
            .entries
            .iter()
            .filter_map(|(id, e)| e.live_path().map(|p| (p.to_string(), id.clone())))
            .filter(|(p, _)| self.listed(who, p, &folder))
            .collect();
        notes.sort();
        let total = notes.len();
        notes.truncate(max);
        let index = self.index();
        let list: Vec<Value> = notes
            .iter()
            .map(|(path, id)| json!({"path": path, "id": id, "title": index.title(id)}))
            .collect();
        Ok(json!({"notes": list, "total": total, "truncated": total > max}))
    }

    fn read_note(&mut self, who: &Access, args: &Value) -> ToolResult {
        let (id, path) = self.target(who, args)?;
        let doc = self.doc(&id).expect("target checks the doc");
        Ok(json!({"id": id, "path": path, "content": docmodel::project(doc)}))
    }

    fn search(&mut self, who: &Access, args: &Value) -> ToolResult {
        let query = req_str(args, "query")?;
        let max = limit(args, 20, 200)?;
        // As `listed` with no folder; it cannot be called while the index is borrowed.
        let shared_ok = who.folder.as_deref().is_some_and(in_shared_dir);
        let hits = self
            .index()
            .search(query, max, |p| {
                who.sees(p) && (shared_ok || !in_shared_dir(p))
            })
            .map_err(|e| format!("Search failed: {e}"))?
            .ok_or("The query has no words to search for.")?;
        let results: Vec<Value> = hits
            .into_iter()
            .map(|h| json!({"path": h.path, "id": h.id, "title": h.title, "snippet": h.snippet}))
            .collect();
        Ok(json!({"results": results}))
    }

    fn query_notes(&mut self, who: &Access, args: &Value) -> ToolResult {
        let filter = match args.get("filter") {
            Some(v) => json_filter(v)?,
            None => FilterNode::default(),
        };
        let view = View {
            version: nisaba_core::VIEW_FORMAT,
            filter,
            sort: sort_keys(args.get("sort"))?,
            ..View::default()
        };
        let max = limit(args, 100, 1000)?;
        let q = view_sql(&view);
        let rows = self
            .index()
            .view(&q)
            .map_err(|e| format!("The query failed: {e}"))?;
        let rows: Vec<_> = rows.into_iter().filter(|h| who.sees(&h.path)).collect();
        let total = rows.len();
        let out: Vec<Value> = rows
            .into_iter()
            .take(max)
            .map(|h| {
                let props = self
                    .doc(&h.id)
                    .map(|d| props_json(&docmodel::read_props(d)))
                    .unwrap_or_else(|| json!({}));
                json!({"path": h.path, "id": h.id, "title": h.title, "properties": props})
            })
            .collect();
        Ok(json!({"notes": out, "total": total, "truncated": total > max}))
    }

    fn backlinks(&mut self, who: &Access, args: &Value) -> ToolResult {
        let (id, path) = self.target(who, args)?;
        let hits = self
            .index()
            .backlinks(&id)
            .map_err(|e| format!("The query failed: {e}"))?;
        let links: Vec<Value> = hits
            .into_iter()
            .filter(|h| who.sees(&h.path))
            .map(|h| {
                json!({"path": h.path, "id": h.id, "title": h.title, "line": h.line, "property": h.prop_key})
            })
            .collect();
        Ok(json!({"note": {"path": path, "id": id}, "backlinks": links}))
    }

    // ---- writes ------------------------------------------------------------

    /// Edit doc `id` as `peer` and send the change. Returns the update's ref.
    fn edit_doc(
        &mut self,
        id: &str,
        peer: u64,
        msg: &str,
        f: impl FnOnce(&LoroDoc),
    ) -> Option<u64> {
        let doc = self.docs.entry(id.to_string()).or_default().clone();
        let vv0 = doc.oplog_vv();
        let _ = doc.set_peer_id(peer);
        f(&doc);
        commit(&doc, msg);
        self.send_since(id, &doc, &vv0)
    }

    fn edit_manifest(&mut self, peer: u64, msg: &str, f: impl FnOnce(&LoroDoc)) -> Option<u64> {
        let m = self.manifest.clone();
        let vv0 = m.oplog_vv();
        let _ = m.set_peer_id(peer);
        f(&m);
        commit(&m, msg);
        self.send_since(MANIFEST_ID, &m, &vv0)
    }

    /// Start a write: the caller's peer id, and its registration if needed.
    fn begin(&mut self, who: &Access) -> (u64, Vec<u64>) {
        let peer = self.peer_for(who);
        let refs = self.register(who, peer).into_iter().collect();
        (peer, refs)
    }

    /// The answer of a write tool, read after the acks: the server may have
    /// renamed the note to settle a path clash meanwhile.
    fn done(refs: Vec<u64>, id: String, changed: bool) -> Done {
        Done {
            refs,
            finish: Box::new(move |r: &mut Replica| {
                let path = r.entries.get(&id).and_then(|e| e.path.clone());
                Ok(json!({"id": id, "path": path, "changed": changed}))
            }),
        }
    }

    fn create_note(&mut self, who: &Access, args: &Value) -> Result<Done, String> {
        let path = access::normalise_path(req_str(args, "path")?)?;
        self.check_write(who, &path)?;
        if let Some(other) = self.taken(&path, None) {
            return Err(format!(
                "A note already exists at {path} (id {other}). Use update_note to change it, or pick another path."
            ));
        }
        let parsed = parse(opt_str(args, "content")?.unwrap_or(""));
        if let Some(e) = &parsed.error {
            return Err(format!("The frontmatter could not be read: {e}"));
        }
        let id = nisaba_core::new_id();
        let mut props = Props::new();
        props.insert("id".into(), PropValue::String(id.clone()));
        for (k, v) in parsed.props {
            if k != "id" {
                props.insert(k, v);
            }
        }
        let (peer, mut refs) = self.begin(who);
        let msg = format!("mcp: create_note {path}");
        // The doc first, so the server never sees an entry without a doc.
        refs.extend(self.edit_doc(&id, peer, &msg, |doc| {
            docmodel::apply_parsed(doc, &props, &parsed.body)
        }));
        refs.extend(self.edit_manifest(peer, &msg, |m| manifest::add_file(m, &id, &path)));
        Ok(Self::done(refs, id, true))
    }

    fn update_note(&mut self, who: &Access, args: &Value) -> Result<Done, String> {
        let (id, path) = self.target(who, args)?;
        self.check_write(who, &path)?;
        let content = req_str(args, "content")?;
        let parsed = parse(content);
        if let Some(e) = &parsed.error {
            return Err(format!("The frontmatter could not be read: {e}"));
        }
        let mut props = Props::new();
        props.insert("id".into(), PropValue::String(id.clone()));
        for (k, v) in parsed.props {
            if k == "id" {
                if v != PropValue::String(id.clone()) {
                    return Err(format!(
                        "The id in the new frontmatter differs from the note's id {id}. An id cannot change; leave it out or keep it."
                    ));
                }
                continue;
            }
            props.insert(k, v);
        }
        let (peer, mut refs) = self.begin(who);
        let before = self.doc(&id).map(LoroDoc::oplog_vv).unwrap_or_default();
        refs.extend(self.edit_doc(&id, peer, "mcp: update_note", |doc| {
            docmodel::apply_parsed(doc, &props, &parsed.body)
        }));
        let changed = self.doc(&id).map(LoroDoc::oplog_vv).unwrap_or_default() != before;
        Ok(Self::done(refs, id, changed))
    }

    fn edit_note(&mut self, who: &Access, args: &Value) -> Result<Done, String> {
        let (id, path) = self.target(who, args)?;
        self.check_write(who, &path)?;
        let old = normalize_newlines(req_str(args, "old_text")?);
        let new = normalize_newlines(req_str(args, "new_text")?);
        if old.is_empty() {
            return Err("old_text is empty. Give the exact text to replace.".into());
        }
        let body = self
            .doc(&id)
            .map(|d| d.get_text(docmodel::BODY).to_string())
            .unwrap_or_default();
        let found: Vec<usize> = body.match_indices(old.as_str()).map(|(i, _)| i).collect();
        let at = match found.as_slice() {
            [one] => *one,
            [] => {
                return Err(format!(
                    "old_text was not found in the text of {path}. It must match exactly, spaces and line breaks included; read_note shows the current text. Frontmatter is changed with set_properties."
                ))
            }
            many => {
                return Err(format!(
                    "old_text occurs {} times in {path}. Include more of the surrounding text so it matches once.",
                    many.len()
                ))
            }
        };
        let pos = body[..at].chars().count();
        let len = old.chars().count();
        let (peer, mut refs) = self.begin(who);
        refs.extend(self.edit_doc(&id, peer, "mcp: edit_note", |doc| {
            let _ = doc.get_text(docmodel::BODY).splice(pos, len, &new);
        }));
        Ok(Self::done(refs, id, old != new))
    }

    fn set_properties(&mut self, who: &Access, args: &Value) -> Result<Done, String> {
        let (id, path) = self.target(who, args)?;
        self.check_write(who, &path)?;
        let set = match args.get("set") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(m)) => m.clone(),
            Some(_) => return Err("set must be an object of property names and values.".into()),
        };
        let remove: Vec<String> = match args.get("remove") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(a)) => a
                .iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_string)
                        .ok_or("remove must be a list of property names.")
                })
                .collect::<Result<_, _>>()?,
            Some(_) => return Err("remove must be a list of property names.".into()),
        };
        if set.is_empty() && remove.is_empty() {
            return Err("Give properties to set or to remove.".into());
        }
        let doc = self.doc(&id).expect("target checks the doc");
        let mut props = docmodel::read_props(doc);
        let body = doc.get_text(docmodel::BODY).to_string();
        for (k, v) in set {
            if k == "id" {
                return Err("The id cannot be changed.".into());
            }
            if k.trim().is_empty() || k.contains(['\n', '\r']) || k.trim() != k {
                return Err(format!("{k:?} is not a usable property name."));
            }
            let value: PropValue = serde_json::from_value(v).map_err(|e| {
                format!("The value of {k} cannot be stored: {e}. Use text, numbers, booleans, null or lists of those.")
            })?;
            props.insert(k, value);
        }
        for k in &remove {
            if k == "id" {
                return Err("The id cannot be removed.".into());
            }
            props.shift_remove(k);
        }
        let (peer, mut refs) = self.begin(who);
        let before = self.doc(&id).map(LoroDoc::oplog_vv).unwrap_or_default();
        refs.extend(self.edit_doc(&id, peer, "mcp: set_properties", |doc| {
            docmodel::apply_parsed(doc, &props, &body)
        }));
        let changed = self.doc(&id).map(LoroDoc::oplog_vv).unwrap_or_default() != before;
        Ok(Self::done(refs, id, changed))
    }

    fn move_note(&mut self, who: &Access, args: &Value) -> Result<Done, String> {
        let (id, path) = self.target(who, args)?;
        self.check_write(who, &path)?;
        let to = access::normalise_path(req_str(args, "new_path")?)?;
        self.check_write(who, &to)?;
        if to == path {
            return Ok(Self::done(Vec::new(), id, false));
        }
        if let Some(other) = self.taken(&to, Some(&id)) {
            return Err(format!("A note already exists at {to} (id {other})."));
        }
        let (peer, mut refs) = self.begin(who);
        let msg = format!("mcp: move_note {path} -> {to}");
        refs.extend(self.edit_manifest(peer, &msg, |m| {
            manifest::set_path(m, &id, &to);
        }));
        Ok(Self::done(refs, id, true))
    }

    fn delete_note(&mut self, who: &Access, args: &Value) -> Result<Done, String> {
        let (id, path) = self.target(who, args)?;
        self.check_write(who, &path)?;
        // The version this delete has seen: an edit the server has and this
        // replica does not brings the note back (edits beat deletes).
        let seen: VersionVector = self.doc(&id).map(LoroDoc::oplog_vv).unwrap_or_default();
        let (peer, mut refs) = self.begin(who);
        let msg = format!("mcp: delete_note {path}");
        refs.extend(self.edit_manifest(peer, &msg, |m| {
            manifest::set_deleted(m, &id, Some(&seen));
        }));
        Ok(Done {
            refs,
            finish: Box::new(move |_| Ok(json!({"id": id, "path": path, "deleted": true}))),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cond(t: &str) -> FilterNode {
        FilterNode::Cond(parse_filter(t).unwrap())
    }

    #[test]
    fn text_filters() {
        assert_eq!(text_filter("type == topic").unwrap(), cond("type == topic"));
        assert_eq!(
            text_filter("type == topic and status != done").unwrap(),
            FilterNode::All(vec![cond("type == topic"), cond("status != done")])
        );
        assert_eq!(
            text_filter("a == 1 or b == 2 AND c is empty").unwrap(),
            FilterNode::Any(vec![
                cond("a == 1"),
                FilterNode::All(vec![cond("b == 2"), cond("c is empty")])
            ])
        );
        assert_eq!(
            text_filter("title == \"Tom and Jerry\"").unwrap(),
            cond("title == \"Tom and Jerry\"")
        );
        assert_eq!(text_filter("  ").unwrap(), FilterNode::default());
        assert!(text_filter("a == 1 and").is_err());
        assert!(text_filter("nonsense").is_err());
    }

    #[test]
    fn json_filters_and_sorts() {
        let f = json_filter(&json!({"any": ["a == 1", {"not": ["b is empty"]}]})).unwrap();
        assert_eq!(
            f,
            FilterNode::Any(vec![
                cond("a == 1"),
                FilterNode::Not(vec![cond("b is empty")])
            ])
        );
        assert!(json_filter(&json!({"some": []})).is_err());
        let s = sort_keys(Some(&json!("due desc, file.name"))).unwrap();
        assert_eq!(s.len(), 2);
        assert!(s[0].descending && s[1].property == "file.name" && !s[1].descending);
    }
}
