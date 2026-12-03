// Order for list properties: the same code as crates/nisaba-core/src/order.rs,
// which explains the scheme. tests/run.ts (check M8) compares the two on
// random lists.
//
// Position keys are strings over 0-9A-Za-z, compared by code point (which
// for these characters is byte order), never ending in `0`. Entries without
// a position count as position "".

const DIGITS = '0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz';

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

const digit = (c: string | undefined) => (c === undefined ? -1 : DIGITS.indexOf(c));

const validKey = (k: string) => k.length > 0 && [...k].every((c) => digit(c) >= 0) && !k.endsWith('0');

function midpoint(a: string, b: string | null): string {
  if (b !== null) {
    let n = 0;
    while (n < b.length && (a[n] ?? '0') === b[n]) n++;
    if (n > 0) return b.slice(0, n) + midpoint(a.slice(n), b.slice(n));
  }
  const da = a.length ? Math.max(0, digit(a[0])) : 0;
  const db = b === null ? DIGITS.length : Math.max(0, digit(b[0]));
  if (db - da > 1) return DIGITS[Math.floor((da + db + 1) / 2)];
  if (b !== null && b.length > 1) return b[0];
  return DIGITS[da] + midpoint(a.slice(1), null);
}

/** A key after `lo` ("" for the start) and before `hi` (null for the end), or null when there is none. */
export function keyBetween(lo: string, hi: string | null): string | null {
  if (lo !== '' && !validKey(lo)) return null;
  if (hi !== null && (!validKey(hi) || byCodePoint(lo, hi) >= 0)) return null;
  return midpoint(lo, hi);
}

/** `n` keys in order between `lo` and `hi`. */
export function keysBetween(lo: string, hi: string | null, n: number): string[] | null {
  if (n === 0) return [];
  const mid = keyBetween(lo, hi);
  if (mid === null) return null;
  const before = Math.floor(n / 2);
  const left = keysBetween(lo, mid, before);
  const right = keysBetween(mid, hi, n - 1 - before);
  if (!left || !right) return null;
  return [...left, mid, ...right];
}

/** A value that is switched on, with its position. */
export interface ListEntry {
  value: string;
  pos: string;
}

export function sortEntries(entries: ListEntry[]): ListEntry[] {
  return entries.sort((a, b) => byCodePoint(a.pos, b.pos) || byCodePoint(a.value, b.value));
}

export interface ListPlan {
  remove: string[];
  place: ListEntry[];
}

/** Which positions of `seq` form its longest increasing subsequence. */
function increasingRun(seq: number[]): boolean[] {
  const tails: number[] = [];
  const prev: (number | null)[] = seq.map(() => null);
  for (let i = 0; i < seq.length; i++) {
    let lo = 0;
    let hi = tails.length;
    while (lo < hi) {
      const m = (lo + hi) >> 1;
      if (seq[tails[m]] < seq[i]) lo = m + 1;
      else hi = m;
    }
    prev[i] = lo > 0 ? tails[lo - 1] : null;
    if (lo === tails.length) tails.push(i);
    else tails[lo] = i;
  }
  const keep = seq.map(() => false);
  let at: number | null = tails.length ? tails[tails.length - 1] : null;
  while (at !== null) {
    keep[at] = true;
    at = prev[at];
  }
  return keep;
}

/** The edits that make the list `want`, given the entries that are on now (`plan_list` in Rust). */
export function planList(currentIn: ListEntry[], want: string[]): ListPlan {
  const current = sortEntries(currentIn.map((e) => ({ ...e })));
  const wanted: string[] = [];
  for (const w of want) if (!wanted.includes(w)) wanted.push(w);
  const plan: ListPlan = { remove: [], place: [] };
  for (const e of current) if (!wanted.includes(e.value)) plan.remove.push(e.value);
  const kept = current.filter((e) => wanted.includes(e.value));
  if (kept.length === wanted.length && kept.every((e, i) => e.value === wanted[i])) return plan;

  const index = wanted.map((w) => {
    const i = kept.findIndex((e) => e.value === w);
    return i < 0 ? null : i;
  });
  const seq = index.filter((i): i is number => i !== null);
  const run = increasingRun(seq);
  const anchor = wanted.map(() => false);
  let k = 0;
  index.forEach((at, i) => {
    if (at !== null) anchor[i] = run[k++];
  });

  let place: ListEntry[] = [];
  let lo = '';
  let room = true;
  for (let i = 0; i < wanted.length; ) {
    if (anchor[i]) {
      lo = kept[index[i]!].pos;
      i++;
      continue;
    }
    let j = i;
    while (j < wanted.length && !anchor[j]) j++;
    const hi = j < wanted.length ? kept[index[j]!].pos : null;
    const keys = keysBetween(lo, hi, j - i);
    if (!keys) {
      room = false;
      break;
    }
    for (let x = i; x < j; x++) place.push({ value: wanted[x], pos: keys[x - i] });
    i = j;
  }
  if (!room) {
    const keys = keysBetween('', null, wanted.length)!;
    place = wanted
      .map((value, i) => ({ value, pos: keys[i] }))
      .filter((p) => !kept.some((e) => e.value === p.value && e.pos === p.pos));
  }
  plan.place = place;
  return plan;
}

// Frontmatter key order (`sort_keys` and `plan_keys` in Rust). Keys without a
// position go after the others, by name; "~" stands in for them, which sorts
// after every key and is not one, so planning next to it gives every key a
// new position.
const UNPLACED = '~';
const keyPos = (pos: string) => (pos === '' ? UNPLACED : pos);

/** Sort frontmatter keys into file order: by position, then keys without one by name. */
export function sortKeys(entries: ListEntry[]): ListEntry[] {
  return entries.sort((a, b) => byCodePoint(keyPos(a.pos), keyPos(b.pos)) || byCodePoint(a.value, b.value));
}

/** The positions to set so that keys read in the order `want`. */
export function planKeys(current: ListEntry[], want: string[]): ListEntry[] {
  return planList(
    current.map((e) => ({ value: e.value, pos: keyPos(e.pos) })),
    want,
  ).place;
}
