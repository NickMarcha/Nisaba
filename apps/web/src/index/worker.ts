// The offline index: SQLite (the official WebAssembly build) in this worker,
// with rows and queries from nisaba-core, also as WebAssembly.
//
// The database lives in OPFS through the "SAH pool" VFS, which needs no
// cross-origin isolation headers. That VFS takes the pool's files for itself,
// so only one tab can hold it: the writing tab asks for OPFS, read-only tabs
// and browsers without OPFS get an in-memory database built from the docs.
//
// The index is derived from the Loro docs and can be thrown away. When the
// stored one was built by another schema version it is deleted and rebuilt.
import sqlite3InitModule, { type BindableValue, type Database, type PreparedStatement, type SAHPoolUtil, type Sqlite3Static } from '@sqlite.org/sqlite-wasm';
import initCore, * as core from '../generated/nisaba-core/nisaba_core.js';
import type { PropValue, Props } from '../sync/docmodel.ts';
import type { ChangedEvent, Filter, LineEdit, Method, OpenResult, Request, Requests, Row, Schema, Upsert, View } from './types.ts';

/** Bump when what this worker stores changes; core's SCHEMA_VERSION covers the core tables. */
const APP_VERSION = 1;
const FILE = '/index.sqlite3';
const APP_SQL = 'CREATE TABLE IF NOT EXISTS doc_state (id TEXT PRIMARY KEY, fp TEXT NOT NULL);';

interface Statements {
  deleteRecord: string[];
  insertRecord: string;
  insertFts: string;
  insertProp: string;
  insertLink: string;
  insertTag: string;
  insertTask: string;
  renameRecord: string[];
  search: string;
  backlinks: string;
  outlinks: string;
}

interface IndexRows {
  record: { id: string; path: string; name: string; title: string | null; body: string; error: string | null };
  props: { record_id: string; key: string; idx: number; is_list: boolean; value_type: string; value: string | null; value_num: number | null }[];
  links: { record_id: string; target: string; heading: string | null; alias: string | null; embed: boolean; line: number | null; prop_key: string | null }[];
  tags: { record_id: string; tag: string; line: number | null }[];
  tasks: { record_id: string; line: number; checked: boolean; text: string }[];
}

let sqlite3: Sqlite3Static | null = null;
let db: Database | null = null;
let pool: SAHPoolUtil | null = null;
let sql: Statements;

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

function hash(s: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 0x01000193);
  return (h >>> 0).toString(36);
}

/** As `nisaba_core::file_name`: the last path segment without `.md`. */
export const fileName = (path: string) => (path.split('/').pop() ?? path).replace(/\.md$/i, '');

const bindable = (v: unknown): BindableValue => (v === undefined ? null : typeof v === 'boolean' ? (v ? 1 : 0) : (v as BindableValue));

// Prepared statements, kept for reuse: preparing each statement again was
// most of the cost of indexing a doc. View queries vary, so the cache is capped.
const statements = new Map<string, PreparedStatement>();
const MAX_STATEMENTS = 200;

function clearStatements() {
  for (const st of statements.values()) st.finalize();
  statements.clear();
}

function withStatement<T>(text: string, bind: unknown[], use: (st: PreparedStatement) => T): T {
  let st = statements.get(text);
  const cached = st !== undefined || statements.size < MAX_STATEMENTS;
  if (!st) {
    st = db!.prepare(text);
    if (cached) statements.set(text, st);
  }
  try {
    if (bind.length) st.bind(bind.map(bindable));
    return use(st);
  } finally {
    if (cached) st.reset(true);
    else st.finalize();
  }
}

/** Run one statement and return its rows as objects. */
function exec(text: string, bind: unknown[] = []): Record<string, unknown>[] {
  return withStatement(text, bind, (st) => {
    const rows: Record<string, unknown>[] = [];
    while (st.step()) rows.push(st.get({}));
    return rows;
  });
}

function run(text: string, bind: unknown[]) {
  withStatement(text, bind, (st) => st.step());
}

async function installPool(name: string): Promise<SAHPoolUtil> {
  const id = hash(name);
  let last: unknown;
  // Another tab that just gave up the writer role may still hold the files for a moment.
  for (let attempt = 0; attempt < 4; attempt++) {
    try {
      return await sqlite3!.installOpfsSAHPoolVfs({
        name: `nisaba-index-${id}`,
        directory: `.nisaba-index-${id}`,
        initialCapacity: 4,
        forceReinitIfPreviouslyFailed: true,
      } as Parameters<Sqlite3Static['installOpfsSAHPoolVfs']>[0]);
    } catch (e) {
      last = e;
      await sleep(250 * (attempt + 1));
    }
  }
  throw last;
}

function version(): number {
  return core.schemaVersion() * 1000 + APP_VERSION;
}

function createTables() {
  clearStatements();
  db!.exec(core.schemaSql() + APP_SQL + `PRAGMA user_version = ${version()};`);
}

async function open(arg: Requests['open'][0]): Promise<OpenResult> {
  const [s] = await Promise.all([sqlite3InitModule(), initCore()]);
  sqlite3 = s;
  sql = core.indexSql() as Statements;
  let reason: string | null = null;
  let fallback: OpenResult['fallback'] = null;
  let rebuilt = false;
  if (arg.persist) {
    if (typeof navigator.storage?.getDirectory !== 'function') {
      reason = 'This webview or browser has no origin private file system (OPFS).';
      fallback = 'missing';
    } else {
      try {
        pool = await installPool(arg.name);
      } catch (e) {
        reason = `The origin private file system could not be opened: ${e instanceof Error ? e.message : String(e)}`;
        fallback = 'failed';
      }
    }
  } else {
    reason = 'Another tab holds the stored index.';
    fallback = 'taken';
  }
  if (pool) {
    try {
      db = new pool.OpfsSAHPoolDb(FILE);
      const have = Number(db.selectValue('PRAGMA user_version'));
      if (have === version() && db.selectValue('PRAGMA quick_check') !== 'ok') throw new Error('damaged index');
      if (have !== version()) {
        rebuilt = true;
        if (have !== 0) {
          db.close();
          pool.unlink(FILE);
          db = new pool.OpfsSAHPoolDb(FILE);
        }
        createTables();
      }
    } catch {
      // A damaged file: the index is derived, so start over.
      try {
        db?.close();
      } catch {
        // already closed
      }
      pool.unlink(FILE);
      db = new pool.OpfsSAHPoolDb(FILE);
      createTables();
      rebuilt = true;
    }
  } else {
    db = new sqlite3.oo1.DB(':memory:', 'c');
    createTables();
    rebuilt = true;
  }
  // The index can be rebuilt from the docs, so it trades crash safety for
  // speed: no flushes and no journal file. A small transaction took 25 ms on
  // OPFS with them and 6 ms without. A crash during a commit can leave a
  // damaged file; the quick_check above finds that on the next start.
  db.exec('PRAGMA synchronous = OFF; PRAGMA journal_mode = MEMORY;');
  return { storage: pool ? 'opfs' : 'memory', reason: pool ? null : reason, fallback: pool ? null : fallback, rebuilt, sqlite: sqlite3.version.libVersion };
}

function pathOf(id: string): string | null {
  return (exec('SELECT path FROM records WHERE id = ?', [id])[0]?.path as string | undefined) ?? null;
}

function apply(arg: Requests['apply'][0]): Requests['apply'][1] {
  const t0 = performance.now();
  const changed = new Set<string>();
  let config = false;
  const touch = (id: string, path: string | null) => {
    changed.add(id);
    if (path?.startsWith('.nisaba/')) config = true;
  };
  db!.transaction(() => {
    for (const id of arg.deletes) {
      touch(id, pathOf(id));
      for (const s of sql.deleteRecord) run(s, [id]);
      run('DELETE FROM doc_state WHERE id = ?', [id]);
    }
    for (const { id, path } of arg.renames) {
      touch(id, pathOf(id));
      touch(id, path);
      for (const s of sql.renameRecord) run(s, [id, path, fileName(path)]);
    }
    for (const u of arg.upserts) insert(u, touch);
  });
  if (changed.size) {
    const ev: ChangedEvent = { event: 'changed', ids: [...changed], config };
    postMessage(ev);
  }
  return { ms: performance.now() - t0 };
}

function insert(u: Upsert, touch: (id: string, path: string | null) => void) {
  touch(u.id, pathOf(u.id));
  touch(u.id, u.path);
  const rows = core.recordRows(u.id, u.path, u.props, u.body) as IndexRows;
  for (const s of sql.deleteRecord) run(s, [u.id]);
  const r = rows.record;
  run(sql.insertRecord, [r.id, r.path, r.name, r.title, r.body, r.error]);
  run(sql.insertFts, [r.id, r.name, r.title, r.body]);
  for (const p of rows.props) run(sql.insertProp, [p.record_id, p.key, p.idx, p.is_list, p.value_type, p.value, p.value_num]);
  for (const l of rows.links) run(sql.insertLink, [l.record_id, l.target, l.heading, l.alias, l.embed, l.line, l.prop_key]);
  for (const t of rows.tags) run(sql.insertTag, [t.record_id, t.tag, t.line]);
  for (const t of rows.tasks) run(sql.insertTask, [t.record_id, t.line, t.checked, t.text]);
  run('INSERT OR REPLACE INTO doc_state (id, fp) VALUES (?, ?)', [u.id, u.fp]);
}

type PropRow = { record_id: string; key: string; idx: number; is_list: number; value_type: string; value: string | null; value_num: number | null };

function propValue(r: PropRow): PropValue {
  switch (r.value_type) {
    case 'string':
      return r.value ?? '';
    case 'int':
    case 'float':
      return r.value_num ?? Number(r.value);
    case 'bool':
      return r.value === 'true';
    case 'yaml':
      return { $yaml: r.value ?? '' };
    default:
      return null;
  }
}

/** Properties of these records, rebuilt from the `props` table. */
function propsOf(ids: string[]): Map<string, Props> {
  const out = new Map<string, Props>(ids.map((id) => [id, {}]));
  if (!ids.length) return out;
  const rows = exec(
    'SELECT record_id, key, idx, is_list, value_type, value, value_num FROM props WHERE record_id IN (SELECT value FROM json_each(?)) ORDER BY record_id, key, idx',
    [JSON.stringify(ids)],
  ) as unknown as PropRow[];
  for (const r of rows) {
    const props = out.get(r.record_id)!;
    if (r.key === 'id') continue;
    if (r.is_list) {
      const list = (props[r.key] as PropValue[] | undefined) ?? [];
      if (r.value_type !== 'empty_list') list.push(propValue(r));
      props[r.key] = list;
    } else props[r.key] = propValue(r);
  }
  return out;
}

function ofTypeIds(type: string, under: string): { id: string; path: string }[] {
  return exec(
    "SELECT r.id, r.path FROM records r JOIN props p ON p.record_id = r.id AND p.key = 'type' AND p.idx = 0 AND p.value = ? WHERE r.path LIKE ? ORDER BY r.path",
    [type, under + '%'],
  ) as { id: string; path: string }[];
}

function runView(view: View): Requests['runView'][1] {
  const t0 = performance.now();
  const q = core.viewSql(view) as { sql: string; params: (string | number)[] };
  const recs = exec(q.sql, q.params) as { id: string; path: string; name: string; title: string | null }[];
  const props = propsOf(recs.map((r) => r.id));
  const rows: Row[] = recs.map((r) => ({ ...r, props: props.get(r.id) ?? {} }));
  return { rows, ms: performance.now() - t0 };
}

const handlers: { [M in Method]: (arg: Requests[M][0]) => Requests[M][1] | Promise<Requests[M][1]> } = {
  open,
  apply,
  states: () => exec("SELECT r.id, r.path, COALESCE(d.fp, '') AS fp FROM records r LEFT JOIN doc_state d ON d.id = r.id") as { id: string; path: string; fp: string }[],
  count: () => Number(db!.selectValue('SELECT count(*) FROM records')),
  search: ({ text, limit }) => {
    const q = core.ftsQuery(text);
    return q ? (exec(sql.search, [q, limit]) as unknown as Requests['search'][1]) : [];
  },
  backlinks: ({ id }) => exec(sql.backlinks, [id]) as unknown as Requests['backlinks'][1],
  outlinks: ({ id }) => exec(sql.outlinks, [id]) as unknown as Requests['outlinks'][1],
  schemas: () => {
    const found = ofTypeIds('schema', '.nisaba/');
    const props = propsOf(found.map((f) => f.id));
    return found.flatMap((f) => {
      const schema = core.parseSchema(props.get(f.id)) as Schema | null;
      return schema ? [{ ...f, schema }] : [];
    });
  },
  views: () => {
    const found = ofTypeIds('view', '.nisaba/');
    const props = propsOf(found.map((f) => f.id));
    return found.flatMap((f) => {
      const view = core.parseView(props.get(f.id)) as View | null;
      return view ? [{ ...f, view }] : [];
    });
  },
  runView: ({ view }) => runView(view),
  keys: () =>
    exec(
      "SELECT p.key FROM props p JOIN records r ON r.id = p.record_id WHERE p.key != 'id' AND r.path NOT LIKE '.nisaba/%' GROUP BY p.key ORDER BY count(*) DESC, p.key LIMIT 200",
    ).map((r) => r.key as string),
  ofType: ({ type }) =>
    exec(
      "SELECT r.id, r.path, r.name, r.title FROM records r WHERE r.id IN (SELECT p.record_id FROM props p WHERE p.key = 'type' AND p.value = ?) AND r.path NOT LIKE '.nisaba/%' ORDER BY r.name COLLATE NOCASE",
      [type],
    ) as Requests['ofType'][1],
  parseFilter: ({ text }) => core.parseFilter(text) as Filter,
  viewProps: ({ view }) => ({ props: core.viewProps(view) as Props, remove: core.oldViewKeys() as string[] }),
  lineDiff: ({ old, new: next }) => core.lineDiff(old, next) as LineEdit[],
  close: () => {
    clearStatements();
    db?.close();
    db = null;
    // Give the files back so another tab can open the stored index.
    pool?.pauseVfs();
    return null;
  },
};

let queue: Promise<unknown> = Promise.resolve();
self.onmessage = (e: MessageEvent<Request>) => {
  const { id, method, arg } = e.data;
  queue = queue.then(async () => {
    try {
      if (!db && method !== 'open' && method !== 'close') throw new Error('the index is not open');
      const value = await (handlers[method] as (a: unknown) => unknown)(arg);
      postMessage({ id, ok: true, value });
    } catch (err) {
      postMessage({ id, ok: false, error: err instanceof Error ? err.message : String(err) });
    }
  });
};
