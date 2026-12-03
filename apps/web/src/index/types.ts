// Shapes shared by the index worker and the page. Schema and view objects
// come from nisaba-core (`parseSchema`, `parseView`) and keep its field names.
import type { PropValue, Props } from '../sync/docmodel.ts';

export type PropertyType = 'text' | 'number' | 'date' | 'select' | 'multi_select' | 'relation' | 'checkbox';

export interface PropertyDef {
  key: string;
  type: PropertyType;
  options: string[];
  target_type: string | null;
}

export interface Schema {
  name: string;
  version: number | null;
  properties: PropertyDef[];
  errors: string[];
}

export type Layout = 'table' | 'kanban' | 'calendar';
export type FilterOp = 'eq' | 'ne' | 'gt' | 'ge' | 'lt' | 'le' | 'contains' | 'not_contains' | 'empty' | 'not_empty';

export interface Filter {
  property: string;
  op: FilterOp;
  value: string | null;
}

/** A view's filter: a condition, or a group whose items all match, any matches, or none matches. */
export type FilterNode = { cond: Filter } | { all: FilterNode[] } | { any: FilterNode[] } | { not: FilterNode[] };

export interface SortKey {
  property: string;
  descending: boolean;
}

export interface View {
  /** `nisaba_view` from the file; 0 for the provisional format, which is rewritten on save. */
  version: number;
  name: string | null;
  layout: Layout;
  filter: FilterNode;
  columns: string[];
  sort: SortKey[];
  group_by: string | null;
  date_property: string | null;
  errors: string[];
}

/** A record as the index sends it to views. `props` has no `id`. */
export interface Row {
  id: string;
  path: string;
  name: string;
  title: string | null;
  props: Props;
}

export interface SearchHit {
  id: string;
  path: string;
  title: string | null;
  /** Body text around the match, with U+0001 and U+0002 around matched words. */
  snippet: string;
}

export interface Backlink {
  id: string;
  path: string;
  title: string | null;
  line: number | null;
  prop_key: string | null;
}

export interface Outlink {
  target: string;
  heading: string | null;
  alias: string | null;
  embed: number;
  line: number | null;
  prop_key: string | null;
  target_id: string | null;
  target_path: string | null;
}

export interface Upsert {
  id: string;
  path: string;
  props: Props;
  body: string;
  /** Fingerprint of the stored doc this came from; empty when unknown. */
  fp: string;
}

export type Storage = 'opfs' | 'memory';

export interface OpenResult {
  storage: Storage;
  /** Why OPFS was not used, when it was not. */
  reason: string | null;
  /**
   * The same as a value: `missing` when the engine has no OPFS (WebKitGTK),
   * `failed` when it could not be opened, `taken` when another tab holds it.
   */
  fallback: 'missing' | 'failed' | 'taken' | null;
  /** True when the stored index was missing or from another schema version. */
  rebuilt: boolean;
  sqlite: string;
}

/** Lines `start_line..start_line + delete_lines` of the old text (from 0) replaced by `insert`. */
export interface LineEdit {
  start_line: number;
  delete_lines: number;
  insert: string[];
}

export interface Requests {
  open: [{ name: string; persist: boolean }, OpenResult];
  apply: [{ upserts: Upsert[]; deletes: string[]; renames: { id: string; path: string }[] }, { ms: number }];
  states: [null, { id: string; path: string; fp: string }[]];
  count: [null, number];
  search: [{ text: string; limit: number }, SearchHit[]];
  backlinks: [{ id: string }, Backlink[]];
  outlinks: [{ id: string }, Outlink[]];
  schemas: [null, { id: string; path: string; schema: Schema }[]];
  views: [null, { id: string; path: string; view: View }[]];
  runView: [{ view: View }, { rows: Row[]; ms: number }];
  keys: [null, string[]];
  ofType: [{ type: string }, { id: string; path: string; name: string; title: string | null }[]];
  parseFilter: [{ text: string }, Filter];
  viewProps: [{ view: View }, { props: Props; remove: string[] }];
  lineDiff: [{ old: string; new: string }, LineEdit[]];
  close: [null, null];
}

export type Method = keyof Requests;
export type Request = { [M in Method]: { id: number; method: M; arg: Requests[M][0] } }[Method];
export type Response = { id: number; ok: true; value: unknown } | { id: number; ok: false; error: string };
/** Sent by the worker after `apply`: which records changed. */
export interface ChangedEvent {
  event: 'changed';
  ids: string[];
  /** Something under `.nisaba/` changed (schemas, views). */
  config: boolean;
}

export type { PropValue, Props };
