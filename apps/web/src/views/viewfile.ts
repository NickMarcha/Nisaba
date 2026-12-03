// Saved views as files: `.nisaba/views/<name>.md` with the fields described
// in nisaba-core's view module (crates/nisaba-core/src/view.rs). The index
// parses them; this file writes them and holds helpers the view components
// share.
import type { PropValue, Props } from '../sync/docmodel.ts';
import type { Filter, FilterOp, PropertyDef, PropertyType, Row, Schema, View } from '../index/types.ts';

export const VIEWS_DIR = '.nisaba/views/';

export const FILTER_OPS: { op: FilterOp; symbol: string; label: string }[] = [
  { op: 'eq', symbol: '==', label: 'is' },
  { op: 'ne', symbol: '!=', label: 'is not' },
  { op: 'contains', symbol: 'contains', label: 'contains' },
  { op: 'not_contains', symbol: '!contains', label: 'does not contain' },
  { op: 'gt', symbol: '>', label: '>' },
  { op: 'ge', symbol: '>=', label: '>=' },
  { op: 'lt', symbol: '<', label: '<' },
  { op: 'le', symbol: '<=', label: '<=' },
  { op: 'empty', symbol: 'is empty', label: 'is empty' },
  { op: 'not_empty', symbol: 'is not empty', label: 'is not empty' },
];

export const takesValue = (op: FilterOp) => op !== 'empty' && op !== 'not_empty';

/** A filter as the view file holds it (as `Filter::to_text` in Rust). */
export function filterText(f: Filter): string {
  const symbol = FILTER_OPS.find((o) => o.op === f.op)!.symbol;
  return takesValue(f.op) ? `${f.property} ${symbol} ${f.value ?? ''}` : `${f.property} ${symbol}`;
}

export const sortText = (view: View) => view.sort.map((s) => `${s.property} ${s.descending ? 'desc' : 'asc'}`).join(', ');

/** The frontmatter of a view file, without `id`. Empty fields are left out. */
export function viewProps(view: View): Props {
  const p: Props = { type: 'view', layout: view.layout };
  if (view.name) p.name = view.name;
  if (view.filters.length) p.filters = view.filters.map(filterText);
  if (view.order.length) p.order = view.order.join(', ');
  if (view.sort.length) p.sort = sortText(view);
  if (view.group_by) p.group_by = view.group_by;
  if (view.date_property) p.date_property = view.date_property;
  return p;
}

export const emptyView = (name: string | null = null): View => ({
  name,
  layout: 'table',
  filters: [],
  order: [],
  sort: [],
  group_by: null,
  date_property: null,
  errors: [],
});

export const PSEUDO: Record<string, string> = { 'file.name': 'Name', 'file.path': 'Path', 'file.folder': 'Folder' };
export const columnLabel = (key: string) => PSEUDO[key] ?? key;

/** The property's definition in the schema of any record type in `rows`, first found. */
export function defFor(key: string, rows: Row[], schemaFor: (type: unknown) => Schema | undefined): PropertyDef | undefined {
  const seen = new Set<unknown>();
  for (const r of rows) {
    const t = r.props.type;
    if (seen.has(t)) continue;
    seen.add(t);
    const d = schemaFor(t)?.properties.find((p) => p.key === key);
    if (d) return d;
    if (seen.size > 20) break;
  }
  return undefined;
}

/** A type for a property with no schema, from its values. */
export function guessType(key: string, rows: Row[]): PropertyType {
  for (const r of rows.slice(0, 200)) {
    const v = r.props[key];
    if (v === undefined || v === null) continue;
    if (typeof v === 'boolean') return 'checkbox';
    if (typeof v === 'number') return 'number';
    if (Array.isArray(v)) return 'multi_select';
    if (typeof v === 'string' && /^\d{4}-\d{2}-\d{2}/.test(v)) return 'date';
    return 'text';
  }
  return 'text';
}

export function display(v: PropValue | undefined): string {
  if (v === undefined || v === null) return '';
  if (Array.isArray(v)) return v.map((x) => display(x)).join(', ');
  if (typeof v === 'object') return v.$yaml;
  return String(v);
}

/** `[[Theo]]` shows as `Theo`. */
export const linkText = (s: string) => s.replace(/^\[\[([^\]|#]+)(?:#[^\]|]*)?(?:\|([^\]]*))?\]\]$/, (_m, t, alias) => alias || t);

/** Turn what was typed into a value of the given type. `null` means remove the property. */
export function parseInput(raw: string, type: PropertyType): PropValue {
  const s = raw.trim();
  if (s === '') return null;
  switch (type) {
    case 'number': {
      const n = Number(s);
      return Number.isFinite(n) ? n : s;
    }
    case 'multi_select':
      return s.split(',').map((x) => x.trim()).filter(Boolean);
    case 'relation':
      return s.startsWith('[[') ? s : `[[${s}]]`;
    default:
      return s;
  }
}

/** The YYYY-MM-DD part of a date value, if it has one. */
export function dayOf(v: PropValue | undefined): string | null {
  if (typeof v !== 'string') return null;
  const m = v.match(/^(\d{4}-\d{2}-\d{2})/);
  return m ? m[1] : null;
}

export const rowLabel = (r: Row) => r.title || r.name;

/** Per-user settings for views, kept in this browser only. */
export const prefs = {
  get<T>(key: string, fallback: T): T {
    try {
      const raw = localStorage.getItem(`nisaba-view:${key}`);
      return raw === null ? fallback : (JSON.parse(raw) as T);
    } catch {
      return fallback;
    }
  },
  set(key: string, value: unknown) {
    try {
      localStorage.setItem(`nisaba-view:${key}`, JSON.stringify(value));
    } catch {
      // storage full or blocked: the setting is lost, nothing else
    }
  },
};
