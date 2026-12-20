import { describe, expect, it, vi } from 'vitest';
import { InputStore, InputValueError, clockReading, fromLiteral, toLiteral, type Input } from './inputs.js';

function store() {
  const s = new InputStore();
  const view = s.define('period', {
    id: 'fld:Parameters/Period',
    caption: 'Period',
    type: 'string',
    domain: { kind: 'list', values: ['YTD', 'QTD', 'MTD'] },
    default: 'YTD',
  });
  const top = s.define('top', { id: 'fld:Parameters/Top', caption: 'Top', type: 'integer', domain: { kind: 'range', min: 1, max: 50 }, default: 10 });
  return { s, view, top };
}

describe('the inputs store', () => {
  it('gets, sets and notifies only the subscribers of the input that changed', () => {
    const { s, view, top } = store();
    const onView = vi.fn();
    const onTop = vi.fn();
    view.subscribe(onView);
    s.subscribe([top.id], onTop);
    view.set('QTD');
    expect(view.get()).toBe('QTD');
    expect(s.get(view.id)).toBe('QTD');
    expect(onView).toHaveBeenCalledTimes(1);
    expect(onTop).not.toHaveBeenCalled();
    view.set('QTD');
    expect(onView).toHaveBeenCalledTimes(1);
    s.reset();
    expect(view.get()).toBe('YTD');
    expect(onView).toHaveBeenCalledTimes(2);
    expect(s.snapshot()).toEqual({ 'fld:Parameters/Period': 'YTD', 'fld:Parameters/Top': 10 });
  });

  it('refuses a value outside the type or the domain, and keeps the one it had', () => {
    const { view, top } = store();
    expect(() => view.set('WTD')).toThrow(InputValueError);
    expect(() => top.set(51)).toThrow(InputValueError);
    expect(() => top.set(1.5)).toThrow(InputValueError);
    expect(() => (top.set as (v: unknown) => void)('5')).toThrow(InputValueError);
    expect(view.get()).toBe('YTD');
    expect(top.get()).toBe(10);
    top.set(50);
    expect(top.get()).toBe(50);
  });

  it('defines an input once: again identically is the same handle, differently is an error', () => {
    const { s, view } = store();
    expect(s.define('period', { id: view.id, caption: 'Period', type: 'string', domain: { kind: 'list', values: ['YTD', 'QTD', 'MTD'] }, default: 'YTD' })).toBe(view);
    expect(() => s.define('period', { id: view.id, caption: 'Period', type: 'string', domain: { kind: 'any' }, default: 'YTD' })).toThrow();
  });

  it('holds a default outside its domain refused, without throwing, until a valid value is set', () => {
    const { s, view } = store();
    const odd = s.define('other', { id: 'x', caption: 'X', type: 'string', domain: { kind: 'list', values: ['a'] }, default: 'b' });
    expect(odd.get()).toBe('b');
    expect(odd.refusal()).toMatch(/X: b is not one of its values/);
    expect(view.refusal()).toBeUndefined();
    expect(() => odd.set('c')).toThrow(InputValueError);
    odd.set('a');
    expect(odd.refusal()).toBeUndefined();
    s.reset();
    expect(odd.get()).toBe('b');
    expect(s.refusal(odd.id)).toMatch(/not one of its values/);
  });

  it('reads the clock once, and again only on a refresh or the first change after midnight', () => {
    const { s, view } = store();
    let at = new Date('2024-02-28T23:59:59.900Z');
    s.setClockZone('UTC');
    const clock = s.defineClock(() => at);
    expect(clock.now.get()).toBe('2024-02-28T23:59:59');
    expect(clock.today.get()).toBe('2024-02-28');
    const onClock = vi.fn();
    s.subscribe([clock.today.id, clock.now.id], onClock);
    expect(() => s.set(clock.now.id, '2024-03-01T00:00:00')).toThrow();

    // Midnight passes with nobody touching the page: nothing changes, nothing re-queries.
    at = new Date('2024-02-29T00:00:00Z');
    expect(clock.today.get()).toBe('2024-02-28');
    expect(onClock).not.toHaveBeenCalled();

    // The first change after it reads the clock again, in the same change: one notification.
    const onView = vi.fn();
    view.subscribe(onView);
    view.set('QTD');
    expect(clock.today.get()).toBe('2024-02-29');
    expect(clock.now.get()).toBe('2024-02-29T00:00:00');
    expect(onClock).toHaveBeenCalledTimes(1);
    expect(onView).toHaveBeenCalledTimes(1);

    // Later the same day, a change keeps the reading; a refresh takes a new one.
    at = new Date('2024-02-29T08:30:00Z');
    view.set('MTD');
    expect(clock.now.get()).toBe('2024-02-29T00:00:00');
    s.readClock();
    expect(clock.now.get()).toBe('2024-02-29T08:30:00');
    expect(onClock).toHaveBeenCalledTimes(2);

    // Reset is the parameters' saved state; the clock keeps its reading.
    s.reset();
    expect(view.get()).toBe('YTD');
    expect(clock.now.get()).toBe('2024-02-29T08:30:00');
  });

  it('pins the clock at a reading: no refresh or midnight moves it', () => {
    const { s, view } = store();
    let at = new Date('2024-12-31T12:00:00Z');
    s.setClockZone('UTC');
    const clock = s.defineClock(() => at);
    s.pinClock('1999-12-31T23:59:59');
    expect(clock.today.get()).toBe('1999-12-31');
    at = new Date('2025-01-01T00:00:00Z');
    view.set('QTD');
    s.readClock();
    expect(clock.now.get()).toBe('1999-12-31T23:59:59');
    expect(() => s.pinClock('1999-12-31')).toThrow(InputValueError);
  });

  it('reads the clock on the wall clock of the zone the app sets, and never without one', () => {
    const at = new Date('2026-12-13T01:28:36Z');
    expect(clockReading(at, 'UTC')).toBe('2026-12-13T01:28:36');
    expect(clockReading(at, 'America/Los_Angeles')).toBe('2026-12-12T17:28:36');
    expect(clockReading(new Date('2026-07-01T06:00:00Z'), 'Asia/Kolkata')).toBe('2026-07-01T11:30:00');
    expect(clockReading(new Date('2026-07-01T00:00:00Z'), 'UTC')).toBe('2026-07-01T00:00:00');

    const s = new InputStore();
    expect(() => s.defineClock(() => at)).toThrow(/no time zone/);
    expect(() => s.setClockZone('Mars/Base')).toThrow(RangeError);
    s.setClockZone('America/Los_Angeles');
    s.setClockZone('America/Los_Angeles');
    expect(() => s.setClockZone('UTC')).toThrow();
    expect(s.clockZone).toBe('America/Los_Angeles');
    let now = at;
    const clock = s.defineClock(() => now);
    expect(clock.today.get()).toBe('2026-12-12');
    // Midnight in UTC is not midnight in the zone: a change keeps the reading until the zone's.
    const top = s.define('top', { id: 'top', caption: 'Top', type: 'integer', domain: { kind: 'any' }, default: 1 });
    now = new Date('2026-12-13T07:59:59Z');
    top.set(2);
    expect(clock.today.get()).toBe('2026-12-12');
    now = new Date('2026-12-13T08:00:00Z');
    top.set(3);
    expect(clock.now.get()).toBe('2026-12-13T00:00:00');

    // A fixture pins the plan's reading without a zone.
    const pinned = new InputStore();
    pinned.pinClock('2026-12-12T17:28:36');
    expect(pinned.defineClock().today.get()).toBe('2026-12-12');
  });

  it('converts plan literals both ways in the plan form', () => {
    expect(toLiteral('real', 1)).toEqual({ kind: 'real', value: '1.0' });
    expect(fromLiteral('real', { kind: 'real', value: '1.0' })).toBe(1);
    expect(() => fromLiteral('real', { kind: 'real', value: '1' })).toThrow(InputValueError);
    expect(fromLiteral('integer', { kind: 'integer', value: 2n ** 60n })).toBe(2n ** 60n);
    expect(fromLiteral('integer', { kind: 'integer', value: 7n })).toBe(7);
    expect(() => fromLiteral('date', { kind: 'string', value: '2024-01-01' })).toThrow(InputValueError);
    expect(() => toLiteral('date', '2024-02-30')).toThrow(InputValueError);
  });
});

describe('a parameter that opens on a field value', () => {
  const opening = { kind: 'query', query: 'opening-start', dax: 'EVALUATE ROW ( "v", 1 )', column: '[v]' } as const;
  function opened(type: 'date' | 'integer' = 'date') {
    const s = new InputStore();
    const start: Input =
      type === 'date'
        ? s.define('start', { id: 'p:start', caption: 'Start', type: 'date', domain: { kind: 'any' }, default: '2021-09-01', opening })
        : s.define('start', { id: 'p:start', caption: 'Start', type: 'integer', domain: { kind: 'range', min: 1, max: 12 }, default: 9, opening });
    const listener = vi.fn();
    start.subscribe(listener);
    return { s, start, listener };
  }
  const answer = (rows: unknown[][], column = '[v]') => ({ table: { columns: [{ name: column }], rows } });

  it('waits for its query, sent once, then opens on its answer, and resets to it', () => {
    const { s, start, listener } = opened();
    expect(start.pending()).toBe(true);
    expect(s.openings()).toEqual([['p:start', opening]]);
    expect(s.openings()).toEqual([]);
    s.open('p:start', answer([['2021-12-01T00:00:00']]));
    expect(start.pending()).toBe(false);
    expect(start.get()).toBe('2021-12-01');
    expect(start.refusal()).toBeUndefined();
    expect(listener).toHaveBeenCalledTimes(1);
    start.set('2022-01-01');
    s.reset();
    expect(start.get()).toBe('2021-12-01');
  });

  it('notifies its readers when it opens on the saved value', () => {
    const { s, start, listener } = opened();
    s.open('p:start', answer([['2021-09-01']]));
    expect(start.pending()).toBe(false);
    expect(start.refusal()).toBeUndefined();
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it.each([
    ['no row', answer([]), /0 rows, not one/],
    ['several rows', answer([['2021-12-01'], ['2021-11-01']]), /2 rows, not one/],
    ['a blank', answer([[null]]), /a blank/],
    ['another column', answer([['2021-12-01']], '[w]'), /no column \[v\]/],
    ['a value of another type', answer([['December']]), /not a value of type date/],
    ['an error', { error: new Error('the model is paused') }, /the model is paused/],
  ])('refuses the saved value, never opens on it in silence, on %s', (_case, reply, why) => {
    const { s, start, listener } = opened();
    s.open('p:start', reply);
    expect(start.pending()).toBe(false);
    expect(start.get()).toBe('2021-09-01');
    expect(start.refusal()).toMatch(/^parameter:fieldDefault: /);
    expect(start.refusal()).toMatch(why);
    expect(listener).toHaveBeenCalledTimes(1);
    start.set('2021-10-01');
    expect(start.refusal()).toBeUndefined();
  });

  it('refuses a value outside its domain', () => {
    const { s, start } = opened('integer');
    s.open('p:start', answer([[13]]));
    expect(start.get()).toBe(9);
    expect(start.refusal()).toMatch(/parameter:fieldDefault: .*above 12/);
  });

  it("lets a viewer's change win over an answer that comes later", () => {
    const { s, start, listener } = opened();
    start.set('2021-09-01');
    expect(start.pending()).toBe(false);
    expect(listener).toHaveBeenCalledTimes(1);
    s.open('p:start', answer([['2021-12-01']]));
    expect(start.get()).toBe('2021-09-01');
    expect(start.refusal()).toBeUndefined();
  });

  it('holds the saved value refused when the app has no opening query', () => {
    const s = new InputStore();
    const start = s.define('start', {
      id: 'p:start',
      caption: 'Start',
      type: 'date',
      domain: { kind: 'any' },
      default: '2021-09-01',
      opening: { kind: 'refused', reason: 'parameter:fieldDefault: no query' },
    });
    expect(start.pending()).toBe(false);
    expect(s.openings()).toEqual([]);
    expect(start.refusal()).toBe('parameter:fieldDefault: no query');
  });
});
