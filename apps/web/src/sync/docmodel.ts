// The layout of a file's Loro doc, as in crates/nisaba-server/src/docmodel.rs:
//
// - `body`: text, everything after the frontmatter
// - `props`: map of scalar properties
// - `set:<key>`: one map per list property, value -> true/false, so that
//   concurrent adds of different values both survive
//
// readProps must give the same result as `read_props` in Rust, since the server
// projects the file from the same doc. tests/model.ts checks that through a
// server in vault mode.
//
// Numbers: loro-crdt stores a JavaScript number without a fraction as an
// integer (I64) and any other as a float, so the browser cannot write `3.0`;
// it is written as `3`. Reading gives a number either way.
import type { LoroDoc, LoroMap } from 'loro-crdt';

export const BODY = 'body';
export const PROPS = 'props';
export const SET_PREFIX = 'set:';
export const YAML_KEY = '$yaml';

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

/** Compare strings by code point, which is the byte order Rust sorts UTF-8 strings in. */
export function byCodePoint(a: string, b: string): number {
  const x = [...a];
  const y = [...b];
  for (let i = 0; i < Math.min(x.length, y.length); i++) {
    const d = x[i].codePointAt(0)! - y[i].codePointAt(0)!;
    if (d !== 0) return d;
  }
  return x.length - y.length;
}

/** Properties as the file shows them: scalars from `props`, lists from the `set:` maps (values switched on, sorted). */
export function readProps(doc: LoroDoc): Props {
  const root = doc.toJSON() as Record<string, unknown>;
  const props: Props = {};
  const scalars = root[PROPS];
  if (scalars && typeof scalars === 'object') {
    for (const [k, v] of Object.entries(scalars)) props[k] = toProp(v);
  }
  for (const [k, v] of Object.entries(root)) {
    if (!k.startsWith(SET_PREFIX) || !v || typeof v !== 'object' || Array.isArray(v)) continue;
    const on = Object.entries(v as Record<string, unknown>)
      .filter(([, x]) => x === true)
      .map(([x]) => x)
      .sort(byCodePoint);
    if (on.length === 0) continue;
    props[k.slice(SET_PREFIX.length)] = on;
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

/**
 * Set one property as minimal edits, the way `apply_parsed` does for one key.
 * Does not commit. A list of scalars goes to `set:<key>`; anything else to `props`.
 *
 * One difference from Rust: setting a scalar on a key that holds a list also
 * switches the list's values off. `apply_parsed` leaves them on, and since
 * `read_props` lets lists win, the scalar would not show.
 */
export function setProp(doc: LoroDoc, key: string, value: PropValue): void {
  const current = readProps(doc);
  const scalars = doc.getMap(PROPS);
  const had = current[key];
  if (Array.isArray(value) && value.every(isScalar)) {
    const set = doc.getMap(SET_PREFIX + key);
    const want = value.map(setKey);
    for (const x of want) if (set.get(x) !== true) set.set(x, true);
    if (Array.isArray(had)) for (const x of had.map(setKey)) if (!want.includes(x)) set.set(x, false);
    if (scalars.get(key) !== undefined) scalars.delete(key);
    return;
  }
  if (Array.isArray(had)) switchOff(doc, key, had);
  if (!same(had, value) || scalars.get(key) === undefined) scalars.set(key, value as never);
}

/** Remove a property. Does not commit. */
export function deleteProp(doc: LoroDoc, key: string): void {
  const current = readProps(doc);
  const scalars = doc.getMap(PROPS);
  if (scalars.get(key) !== undefined) scalars.delete(key);
  const v = current[key];
  if (Array.isArray(v)) switchOff(doc, key, v);
}

function switchOff(doc: LoroDoc, key: string, items: PropValue[]) {
  const set: LoroMap = doc.getMap(SET_PREFIX + key);
  for (const x of items.map(setKey)) if (set.get(x) === true) set.set(x, false);
}

/** Fill a new doc: its id and a starting body. Commits. */
export function initDoc(doc: LoroDoc, id: string, text: string): void {
  doc.getMap(PROPS).set('id', id);
  if (text) body(doc).insert(0, text);
  doc.commit({ origin: NON_EDITOR_ORIGIN + 'create', message: 'create' });
}
