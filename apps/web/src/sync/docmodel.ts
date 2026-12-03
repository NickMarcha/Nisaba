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
//
// readProps must give the same result as `read_props` in Rust, since the server
// projects the file from the same doc. tests/run.ts checks that through a
// server in vault mode (section M).
//
// Numbers: loro-crdt stores a JavaScript number without a fraction as an
// integer (I64) and any other as a float, so the browser cannot write `3.0`;
// it is written as `3`. Reading gives a number either way.
import { LoroMap, isContainer, type LoroDoc } from 'loro-crdt';
import { byCodePoint, planList, sortEntries, type ListEntry } from './order.ts';

export { byCodePoint };

export const BODY = 'body';
export const PROPS = 'props';
export const SET_PREFIX = 'set:';
export const YAML_KEY = '$yaml';
export const ON = 'on';
export const POS = 'pos';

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
  return props;
}

/** Keys in file order: `id` first, the rest sorted. */
export function sortedKeys(props: Props): string[] {
  return Object.keys(props).sort((a, b) => (a === 'id' ? -1 : b === 'id' ? 1 : byCodePoint(a, b)));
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
}

/** Fill a new doc: its id and a starting body. Commits. */
export function initDoc(doc: LoroDoc, id: string, text: string): void {
  doc.getMap(PROPS).set('id', id);
  if (text) body(doc).insert(0, text);
  doc.commit({ origin: NON_EDITOR_ORIGIN + 'create', message: 'create' });
}
