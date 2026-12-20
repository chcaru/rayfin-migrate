// The order of a discrete field's members: the data's, a list, or one computed from the chart's rows.

import { isFieldUse, type Field, type FieldUse } from '../fields.js';
import { ALIAS_FORMAT } from '../format.js';
import type { Row } from '../render.js';
import { memberKey, membersInData, orderedMembers, type Member } from './scales.js';
import type { FieldSort, HeaderDescription, MemberOrder, MemberPlacement, MemberSort, OrderAggregate, SortDirection } from './types.js';

const fieldOf = (f: Field | FieldUse): Field => (isFieldUse(f) ? f.field : f);

function isSort(order: MemberOrder): order is MemberSort | FieldSort {
  return typeof order === 'object' && 'by' in order;
}

function isPlacement(order: MemberOrder): order is MemberPlacement {
  return typeof order === 'object' && 'last' in order;
}

function typeRank(v: Member): number {
  if (typeof v === 'number') return 0;
  if (v instanceof Date) return 1;
  if (typeof v === 'boolean') return 2;
  return 3;
}

/**
 * Compares two values as a sort does: numbers and dates by value, text ignoring accents and case,
 * then ignoring case, then by code point (Tableau's captured headers put `Navjeevan` before `NIIT`,
 * `T48` after `T210`, and `Sète` before `Sorgues`), false before true.
 */
export function compareValues(a: Member, b: Member): number {
  const ra = typeRank(a);
  const rb = typeRank(b);
  if (ra !== rb) return ra - rb;
  if (typeof a === 'string' && typeof b === 'string') {
    const fa = fold(a);
    const fb = fold(b);
    if (fa !== fb) return fa < fb ? -1 : 1;
    const la = a.toLowerCase();
    const lb = b.toLowerCase();
    if (la !== lb) return la < lb ? -1 : 1;
    return a < b ? -1 : a > b ? 1 : 0;
  }
  const na = a instanceof Date ? a.getTime() : Number(a);
  const nb = b instanceof Date ? b.getTime() : Number(b);
  return na < nb ? -1 : na > nb ? 1 : 0;
}

const fold = (s: string): string => s.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();

/** Compares two sort values in `direction`: a missing value last either way. */
function compareSorted(a: Member | undefined, b: Member | undefined, direction: SortDirection | undefined): number {
  const am = a === null || a === undefined;
  const bm = b === null || b === undefined;
  if (am || bm) return am === bm ? 0 : am ? 1 : -1;
  const c = compareValues(a, b);
  return direction === 'descending' ? -c : c;
}

function combine(aggregate: OrderAggregate | undefined, current: Member | undefined, value: unknown): Member | undefined {
  if (value === null || value === undefined) return current;
  const v = value as Member;
  if (current === undefined || current === null) return v;
  if (aggregate === 'min') return compareValues(v, current) < 0 ? v : current;
  if (aggregate === 'max') return compareValues(v, current) > 0 ? v : current;
  return typeof current === 'number' && typeof v === 'number' ? current + v : current;
}

/** The combinations of a shelf's discrete fields, in the order the shelf draws them. */
export interface Combinations {
  /** Each combination's members, outer first. */
  readonly members: readonly (readonly Member[])[];
  /** For each row, the index of its combination. */
  readonly of: Int32Array;
}

/**
 * The member order of each discrete field of a chart. Computed orders take their values from `rows`,
 * all of the chart's rows as the query returns them, so that the part of them a scrolling table
 * draws is ordered as the whole is.
 */
export class MemberOrders {
  private readonly lists = new Map<string, readonly Member[] | null>();

  constructor(
    private readonly headers: readonly HeaderDescription[],
    private readonly rows: readonly Row[],
  ) {}

  private order(f: Field): MemberOrder | undefined {
    return this.headers.find((h) => fieldOf(h.field).name === f.name)?.order;
  }

  /** Whether `f` is ordered within each member of the fields before it on its shelf. */
  nested(f: Field): boolean {
    const order = this.order(f);
    return order !== undefined && order !== 'data' && isSort(order) && order.by !== 'member' && order.nested === true;
  }

  /**
   * The members of `f` in order; null for the data order. A computed order, or a list placing the
   * members it leaves out, lists every member of the rows.
   */
  list(f: Field): readonly Member[] | null {
    const order = this.order(f);
    if (order === undefined || order === 'data') return null;
    if (!isSort(order) && !isPlacement(order)) return order;
    const cached = this.lists.get(f.name);
    if (cached !== undefined) return cached;
    if (isPlacement(order)) {
      const first = order.first ?? [];
      const listed = new Set([...first, ...order.last].map(memberKey));
      const others = membersInData(this.rows, f.name).filter((m) => !listed.has(memberKey(m)));
      const placed = [...first, ...others, ...order.last];
      this.lists.set(f.name, placed);
      return placed;
    }
    // Tableau orders a text field with aliases by its aliases.
    const alias = f.type === 'string' && f.format?.id.startsWith(ALIAS_FORMAT) ? f.format : undefined;
    let value: (m: Member) => Member | undefined = alias ? (m) => (typeof m === 'string' ? alias.format(m) : m) : (m) => m;
    if (order.by !== 'member') {
      const by = fieldOf(order.by).name;
      const values = new Map<string, Member | undefined>();
      for (const r of this.rows) {
        const k = memberKey(r[f.name]);
        values.set(k, combine(order.aggregate, values.get(k), r[by]));
      }
      value = (m) => values.get(memberKey(m));
    }
    const sorted = membersInData(this.rows, f.name)
      .map((m, i) => ({ m, v: value(m), i }))
      .sort((a, b) => compareSorted(a.v, b.v, order.direction) || compareSorted(a.m, b.m, order.by === 'member' ? order.direction : order.ties) || a.i - b.i)
      .map((e) => e.m);
    this.lists.set(f.name, sorted);
    return sorted;
  }

  /**
   * The combinations of `fields` present in `rows`: by the first field's order, then within each of its
   * members by the second's, and so on. A nested order compares a field's members by their values
   * within the combination of the fields before it. `list` gives a field's order where the caller
   * defaults it otherwise.
   */
  combinations(rows: readonly Row[], fields: readonly Field[], list: (f: Field) => readonly Member[] | null = (f) => this.list(f)): Combinations {
    const members = fields.map((f) => orderedMembers(rows, f.name, list(f) ?? undefined));
    const ranks = members.map((ms) => new Map(ms.map((m, i) => [memberKey(m), i])));
    const tuples = rows.map((r) => fields.map((f, d) => ranks[d]?.get(memberKey(r[f.name])) ?? 0));
    const distinct = [...new Set(tuples.map((t) => t.join(',')))].map((s) => s.split(',').map(Number));
    const within = fields.map((f, depth) => (depth > 0 && this.nested(f) ? this.valuesWithin(fields.slice(0, depth), f) : null));
    const keys = (t: readonly number[], to: number): string => t.slice(0, to + 1).map((r, d) => memberKey(members[d]?.[r] ?? null)).join('\n');
    distinct.sort((a, b) => {
      for (let d = 0; d < fields.length; d++) {
        if (a[d] === b[d]) continue;
        const values = within[d];
        if (values) {
          const { direction, ties } = this.order(fields[d] as Field) as FieldSort;
          const c =
            compareSorted(values.get(keys(a, d)), values.get(keys(b, d)), direction) ||
            compareSorted(members[d]?.[a[d] ?? 0] ?? null, members[d]?.[b[d] ?? 0] ?? null, ties);
          if (c !== 0) return c;
        }
        return (a[d] ?? 0) - (b[d] ?? 0);
      }
      return 0;
    });
    const index = new Map(distinct.map((t, i) => [t.join(','), i]));
    return {
      members: distinct.map((t) => t.map((r, d) => members[d]?.[r] ?? null)),
      of: Int32Array.from(tuples, (t) => index.get(t.join(',')) ?? 0),
    };
  }

  /** The values of `f`'s nested order, by the members of `outer` and of `f` joined by newlines. */
  private valuesWithin(outer: readonly Field[], f: Field): Map<string, Member | undefined> {
    const order = this.order(f) as FieldSort;
    const by = fieldOf(order.by).name;
    const values = new Map<string, Member | undefined>();
    for (const r of this.rows) {
      const k = [...outer, f].map((g) => memberKey(r[g.name])).join('\n');
      values.set(k, combine(order.aggregate, values.get(k), r[by]));
    }
    return values;
  }
}
