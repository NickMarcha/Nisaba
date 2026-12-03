// The layout of a file's Loro doc, as in crates/nisaba-server/src/docmodel.rs:
//
// - `body`: text, everything after the frontmatter
// - `props`: map of scalar properties
// - `set:<key>`: one map per list property, one entry per value, so that
//   concurrent adds of different values both survive. An entry is a mergeable
//   map `{on, pos}`; the list is the entries that are on, by position, then by
//   value (see order.ts). Docs from before lists kept their order hold
//   `true`/`false`; `true` counts as on with position "", so such a list reads
//   sorted, and an entry becomes a map only when an edit gives it a position.
// - `keys`: position per frontmatter key, so the file keeps its key order
//   (see sortKeys in order.ts). `id` has none and is always first; keys
//   without a position come last, by name.
//
// readProps must give the same result as `read_props` in Rust, since the server
// projects the file from the same doc. tests/run.ts checks that through a
// server in vault mode (section M).
//
// Numbers: loro-crdt stores a JavaScript number without a fraction as an
// integer (I64) and any other as a float, so the browser cannot write `3.0`;
// it is written as `3`. Reading gives a number either way.
import { LoroMap, isContainer, type LoroDoc } from 'loro-crdt';
import { byCodePoint, planKeys, planList, sortEntries, sortKeys, type ListEntry } from './order.ts';

export { byCodePoint };

export const BODY = 'body';
export const PROPS = 'props';
export const SET_PREFIX = 'set:';
export const YAML_KEY = '$yaml';
export const ON = 'on';
export const POS = 'pos';
export const KEYS = 'keys';

/** A property value, as the file holds it. `{$yaml}` is YAML outside the data model, kept as text. */
export type PropValue = string | number | boolean | null | PropValue[] | { $yaml: string };
export type Props = Record<string, PropValue>;

/** Origin for commits that are not typing in the editor, so the editor's undo skips them. */
export const NON_EDITOR_ORIGIN = 'nisaba:';

export const body = (doc: LoroDoc) => doc.getText(BODY);

function toProp(v: unknown): PropValue {
  if (v === null || v === undefined) return null;
  if (typeof v === 'string' || typeof v === 'number' || typeof v === 'boolean') return v;
  if (Array.isArray(v)) return v.map(toProp);
  if (typeof v === 'object' && !(v instanceof Uint8Array)) {
    const y = (v as Record<string, unknown>)[YAML_KEY];
    return typeof y === 'string' ? { $yaml: y } : null;
  }
  return null;
}

/** The values of a `set:` map (as plain JSON) that are on, in list order. */
function listEntries(set: Record<string, unknown>): ListEntry[] {
  const on: ListEntry[] = [];
  for (const [value, x] of Object.entries(set)) {
    if (x === true) on.push({ value, pos: '' });
    else if (x && typeof x === 'object' && !Array.isArray(x) && (x as Record<string, unknown>)[ON] === true) {
      const pos = (x as Record<string, unknown>)[POS];
      on.push({ value, pos: typeof pos === 'string' ? pos : '' });
    }
  }
  return sortEntries(on);
}

/** Properties as the file shows them: scalars from `props`, lists from the `set:` maps (values switched on, in order). */
export function readProps(doc: LoroDoc): Props {
  const root = doc.toJSON() as Record<string, unknown>;
  const props: Props = {};
  const scalars = root[PROPS];
  if (scalars && typeof scalars === 'object') {
    for (const [k, v] of Object.entries(scalars)) props[k] = toProp(v);
  }
  for (const [k, v] of Object.entries(root)) {
    if (!k.startsWith(SET_PREFIX) || !v || typeof v !== 'object' || Array.isArray(v)) continue;
    const on = listEntries(v as Record<string, unknown>);
    if (on.length === 0) continue;
    props[k.slice(SET_PREFIX.length)] = on.map((e) => e.value);
  }
  // Insertion order, which is file order except for keys that look like
  // numbers (see keyOrder).
  const pos = positions(root);
  const ordered: Props = {};
  if ('id' in props) ordered.id = props.id;
  for (const e of sortKeys(keyEntries(pos, Object.keys(props).filter((k) => k !== 'id')))) ordered[e.value] = props[e.value];
  return ordered;
}

function positions(root: Record<string, unknown>): Record<string, unknown> {
  const m = root[KEYS];
  return m && typeof m === 'object' && !Array.isArray(m) ? (m as Record<string, unknown>) : {};
}

function keyEntries(pos: Record<string, unknown>, keys: string[]): ListEntry[] {
  return keys.map((value) => {
    const p = pos[value];
    return { value, pos: typeof p === 'string' ? p : '' };
  });
}

/**
 * The keys of `props` in file order, as `read_props` in Rust orders them:
 * `id` first, then by position. A plain object cannot hold this order for
 * keys that look like numbers, so callers that show keys use this.
 */
export function keyOrder(doc: LoroDoc, props: Props = readProps(doc)): string[] {
  const pos = positions(doc.toJSON() as Record<string, unknown>);
  const rest = sortKeys(keyEntries(pos, Object.keys(props).filter((k) => k !== 'id'))).map((e) => e.value);
  return 'id' in props ? ['id', ...rest] : rest;
}

/**
 * Put the keys named in `want` first, in that order, and the doc's other
 * keys after them in the order they have. Keys in `want` that the doc does
 * not have are skipped. Makes no edits when the keys are already in that
 * order. Does not commit.
 */
export function orderKeys(doc: LoroDoc, want: string[]): void {
  const props = readProps(doc);
  const have = keyOrder(doc, props).filter((k) => k !== 'id');
  const first = want.filter((k, i) => k !== 'id' && k in props && want.indexOf(k) === i);
  const order = [...first, ...have.filter((k) => !first.includes(k))];
  const pos = positions(doc.toJSON() as Record<string, unknown>);
  const place = planKeys(keyEntries(pos, have), order);
  if (place.length === 0) return;
  const map = doc.getMap(KEYS);
  for (const e of place) map.set(e.value, e.pos);
}

/** Place `key` after the other keys if it has no position yet. Does not commit. */
function placeKey(doc: LoroDoc, key: string) {
  if (key === 'id') return;
  const props = readProps(doc);
  const pos = positions(doc.toJSON() as Record<string, unknown>);
  if (typeof pos[key] === 'string') return;
  const others = keyOrder(doc, props).filter((k) => k !== 'id' && k !== key);
  const current = keyEntries(pos, others);
  const want = [...others, key];
  const place = planKeys(current, want);
  if (place.length === 0) return;
  const map = doc.getMap(KEYS);
  for (const e of place) map.set(e.value, e.pos);
}

export const isScalar = (v: PropValue) => !Array.isArray(v) && !(v !== null && typeof v === 'object');
export const isList = (v: PropValue): v is PropValue[] => Array.isArray(v);

/** The key a list item has in its `set:` map (`set_key` in Rust). */
export function setKey(v: PropValue): string {
  if (typeof v === 'string') return v;
  if (typeof v === 'number' || typeof v === 'boolean') return String(v);
  if (v === null) return 'null';
  return '';
}

const same = (a: PropValue | undefined, b: PropValue | undefined) => JSON.stringify(a) === JSON.stringify(b);

const setMap = (doc: LoroDoc, key: string): LoroMap => doc.getMap(SET_PREFIX + key);

function currentEntries(set: LoroMap): ListEntry[] {
  return listEntries(set.toJSON() as Record<string, unknown>);
}

/** The values of list property `key`, in order. Reads without creating the `set:` map. */
export function list(doc: LoroDoc, key: string): string[] {
  const v = readProps(doc)[key];
  return Array.isArray(v) ? v.map(setKey) : [];
}

function entryMap(v: unknown): LoroMap | null {
  return isContainer(v) && v.kind() === 'Map' ? (v as LoroMap) : null;
}

function switchOff(set: LoroMap, value: string) {
  const v = set.get(value);
  const m = entryMap(v);
  if (m) {
    if (m.get(ON) !== false) m.set(ON, false);
  } else if (v !== false) set.set(value, false);
}

/** Switch a value on at a position. An old true/false entry becomes a mergeable map. */
function place(set: LoroMap, value: string, pos: string) {
  const v = set.get(value);
  let m = entryMap(v);
  if (!m) {
    if (v !== undefined) set.delete(value);
    try {
      m = set.ensureMergeableMap(value);
    } catch {
      m = set.setContainer(value, new LoroMap());
    }
  }
  if (m.get(ON) !== true) m.set(ON, true);
  if (m.get(POS) !== pos) m.set(POS, pos);
}

/** Make list property `key` hold `values` in that order, as minimal edits (`set_list` in Rust). Does not commit. */
export function setList(doc: LoroDoc, key: string, values: string[]): void {
  const set = setMap(doc, key);
  const plan = planList(currentEntries(set), values);
  for (const v of plan.remove) switchOff(set, v);
  for (const e of plan.place) place(set, e.value, e.pos);
}

function clearList(doc: LoroDoc, key: string) {
  const set = setMap(doc, key);
  for (const e of currentEntries(set)) switchOff(set, e.value);
}

/**
 * Set one property as minimal edits, the way `apply_parsed` does for one key.
 * Does not commit. A list of scalars goes to `set:<key>`, in its order; anything else to `props`.
 *
 * Setting a scalar on a key that holds a list also switches the list's
 * values off, as `apply_parsed` does: `read_props` lets lists win, so the
 * scalar would not show otherwise.
 */
export function setProp(doc: LoroDoc, key: string, value: PropValue): void {
  const current = readProps(doc);
  const scalars = doc.getMap(PROPS);
  const had = current[key];
  if (had === undefined) placeKey(doc, key);
  if (Array.isArray(value) && value.every(isScalar)) {
    setList(doc, key, value.map(setKey));
    if (scalars.get(key) !== undefined) scalars.delete(key);
    return;
  }
  if (Array.isArray(had)) clearList(doc, key);
  if (!same(had, value) || scalars.get(key) === undefined) scalars.set(key, value as never);
}

/** Remove a property. Does not commit. */
export function deleteProp(doc: LoroDoc, key: string): void {
  const current = readProps(doc);
  const scalars = doc.getMap(PROPS);
  if (scalars.get(key) !== undefined) scalars.delete(key);
  if (Array.isArray(current[key])) clearList(doc, key);
  if (typeof positions(doc.toJSON() as Record<string, unknown>)[key] === 'string') doc.getMap(KEYS).delete(key);
}

/** Fill a new doc: its id and a starting body. Commits. */
export function initDoc(doc: LoroDoc, id: string, text: string): void {
  doc.getMap(PROPS).set('id', id);
  if (text) body(doc).insert(0, text);
  doc.commit({ origin: NON_EDITOR_ORIGIN + 'create', message: 'create' });
}
