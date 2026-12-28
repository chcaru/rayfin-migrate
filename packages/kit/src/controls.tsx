import { createContext, useContext, useEffect, useId, useMemo, useRef, useState, useSyncExternalStore, type CSSProperties, type ReactElement, type ReactNode } from 'react';
import { fontStack, PT_TO_PX } from './fonts.js';
import { useZoneId } from './layout.js';
import { registerComponent, type ProbeControlContent } from './probe.js';
import type { FilterPredicate, Literal, ScalarType } from './dax/contract.js';
import { exceeds, measureNamesState } from './dax/filter.js';
import { sameLiteral } from './dax/literal.js';
import { automaticNumberFormat, type Formatter } from './format.js';
import type { QueryDefinition } from './query.js';
import {
  InputValueError,
  fromLiteral,
  sameValue,
  toLiteral,
  useInput,
  valueKey,
  type Filter,
  type Input,
  type InputType,
  type InputValue,
} from './state/inputs.js';
import { useQuery } from './useQuery.js';

// Filter and parameter controls, as Tableau draws them in a dashboard zone: a title above a
// drop-down, a list of radio buttons or check boxes, a slider or a text box. Each control is
// controlled (its value comes in, changes go out through `onChange`); one without `onChange` shows
// its value and cannot be changed. `ParameterControl` binds one to an input of the app's store.

/** A value a control offers, with the text it shows for it. */
export interface ControlOption<V> {
  readonly value: V;
  readonly label: string;
}

/** Text values as options that show themselves. */
export function textOptions(values: readonly string[]): ControlOption<string>[] {
  return values.map((value) => ({ value, label: value }));
}

/** Whether a control sets a filter or a parameter (what the probe reports). */
export type ControlKind = 'filter' | 'parameter';

interface ControlBase {
  /** Stable id; the probe reports the control under it. */
  readonly id: string;
  /** The title drawn above the control; absent or empty: none (empty: the zone hides its title). */
  readonly title?: string | undefined;
  readonly kind: ControlKind;
  readonly className?: string | undefined;
}

/** The text Tableau shows for "every value" and for several chosen values in a drop-down. */
export const ALL_LABEL = '(All)';
export const MULTIPLE_LABEL = '(Multiple values)';
/**
 * The text Tableau shows in a filter's drop-down when no value is chosen. Established on a
 * Measure Names filter with no measure ticked; no capture shows it on a filter of a dimension.
 */
export const NONE_LABEL = '(None)';

const TEXT: CSSProperties = { fontFamily: fontStack(undefined), fontSize: 9 * PT_TO_PX, color: '#333333' };
const TITLE: CSSProperties = {
  ...TEXT,
  fontFamily: fontStack('Tableau Semibold'),
  margin: '0 0 4px',
  overflow: 'hidden',
  textOverflow: 'ellipsis',
  whiteSpace: 'nowrap',
};
const FIELD: CSSProperties = {
  ...TEXT,
  boxSizing: 'border-box',
  width: '100%',
  height: 22,
  border: '1px solid #cbcbcb',
  borderRadius: 1,
  background: '#ffffff',
  padding: '0 4px',
};

/** Registers what a control draws with the probe. */
function useControlProbe(id: string, ref: { readonly current: Element | null }, content: () => ProbeControlContent): void {
  const zone = useZoneId();
  const read = useRef(content);
  read.current = content;
  useEffect(
    () =>
      registerComponent(
        'control',
        id,
        zone,
        () => ref.current,
        () => read.current(),
      ),
    [id, zone, ref],
  );
}

/** Why a control refuses what it shows or what was chosen (a parameter whose opening value is not known; a choice a range of members cannot hold): the control says so under its field. */
const ControlNote = createContext<string | undefined>(undefined);
const NOTE: CSSProperties = { ...TEXT, margin: '4px 0 0', color: '#b00020', whiteSpace: 'normal' };

function showsMemberSearch(search: boolean, kind: ControlKind, title: string | undefined): boolean {
  return search && kind === 'filter' && title !== undefined && title.trim() !== '';
}

interface MemberSearch {
  text: string | null;
  setText: (text: string) => void;
  toggle: () => void;
}

function useMemberSearch(): MemberSearch {
  const [text, setText] = useState<string | null>(null);
  return { text, setText, toggle: () => setText((open) => open === null ? '' : null) };
}

function Frame({
  id,
  title,
  className,
  children,
  element,
  search,
  onSearchEnter,
}: {
  id: string;
  title: string | undefined;
  className: string | undefined;
  children: ReactNode;
  element: { current: HTMLDivElement | null };
  search?: MemberSearch | undefined;
  onSearchEnter?: ((text: string) => void) | undefined;
}): ReactElement {
  const note = useContext(ControlNote);
  const searchId = useId();
  const text = search?.text ?? null;
  return (
    <div
      ref={element}
      className={className}
      data-rfm-control={id}
      style={{ ...TEXT, boxSizing: 'border-box', width: '100%', height: '100%', padding: 4, overflow: 'hidden' }}
    >
      {search === undefined ? (
        title !== undefined && title !== '' && <div style={TITLE}>{title}</div>
      ) : (
        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 4, marginBottom: 4 }}>
          <div style={{ ...TITLE, margin: 0 }}>{title}</div>
          <button
            type="button"
            aria-label="Search"
            aria-expanded={text !== null}
            aria-controls={text === null ? undefined : searchId}
            onClick={search.toggle}
            style={{ ...TEXT, flexShrink: 0, display: 'inline-flex', padding: 2, border: 0, background: 'transparent', cursor: 'pointer' }}
          >
            <svg width={12} height={12} viewBox="0 0 12 12" fill="none" stroke="currentColor" aria-hidden="true">
              <circle cx={5} cy={5} r={3.5} />
              <path d="M7.5 7.5 11 11" />
            </svg>
          </button>
        </div>
      )}
      {search !== undefined && text !== null && (
        <input
          id={searchId}
          type="search"
          aria-label="Search members"
          value={text}
          onChange={(e) => search.setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && onSearchEnter !== undefined) {
              e.preventDefault();
              onSearchEnter(text);
            }
          }}
          style={{ ...FIELD, marginBottom: 4 }}
        />
      )}
      {children}
      {note !== undefined && (
        <div role="status" style={NOTE}>
          {note}
        </div>
      )}
    </div>
  );
}

export interface SelectControlProps<V> extends ControlBase {
  /** A drop-down or a list of radio buttons (one value) or check boxes (several). */
  readonly mode: 'dropdown' | 'list';
  /** Several values can be chosen. */
  readonly multiple?: boolean | undefined;
  /** Offer member search on a titled filter list. */
  readonly search?: boolean | undefined;
  /** The values offered, in order. */
  readonly options: readonly ControlOption<V>[];
  /** The values chosen; `null`: every value, offered as the entry `(All)` before the options. */
  readonly value: readonly V[] | null;
  readonly onChange?: ((value: readonly V[] | null) => void) | undefined;
}

/** A drop-down or a list choosing among values. */
export function SelectControl<V>({ id, title, kind, mode, multiple = false, search = false, options, value, onChange, className }: SelectControlProps<V>): ReactElement {
  const element = useRef<HTMLDivElement>(null);
  const name = useId();
  const all = kind === 'filter';
  const showSearch = mode === 'list' && showsMemberSearch(search, kind, title);
  const memberSearch = useMemberSearch();
  const matches = showSearch ? (memberSearch.text ?? '').toLowerCase() : '';
  const chosen = (option: ControlOption<V>): boolean => value === null ? all && multiple : value.some((v) => sameValue(v, option.value));
  const shown =
    value === null
      ? ALL_LABEL
      : value.length === 1
        ? (options.find((o) => sameValue(o.value, value[0])) ?? { label: String(value[0]) }).label
        : value.length === 0
          ? kind === 'filter'
            ? NONE_LABEL
            : ''
          : MULTIPLE_LABEL;
  useControlProbe(id, element, () => ({
    kind,
    title: title ?? null,
    mode,
    multiple,
    shownValue: mode === 'dropdown' ? shown : null,
    members:
      mode === 'list'
        ? [...(all ? [{ label: ALL_LABEL, selected: value === null }] : []), ...options.map((o) => ({ label: o.label, selected: chosen(o) }))]
        : [],
    readouts: [],
    search: showSearch,
  }));
  const readOnly = onChange === undefined;
  if (mode === 'dropdown') {
    const index = value?.length === 1 ? options.findIndex((o) => sameValue(o.value, value[0])) : -1;
    return (
      <Frame id={id} title={title} className={className} element={element}>
        <select
          aria-label={title}
          disabled={readOnly}
          value={value === null ? 'all' : index >= 0 ? String(index) : 'shown'}
          onChange={(e) => onChange?.(e.target.value === 'all' ? null : [options[Number(e.target.value)]!.value])}
          style={FIELD}
        >
          {all && <option value="all">{ALL_LABEL}</option>}
          {index < 0 && value !== null && <option value="shown">{shown}</option>}
          {options.map((o, i) => (
            <option key={i} value={String(i)}>
              {o.label}
            </option>
          ))}
        </select>
      </Frame>
    );
  }
  const toggle = (option: ControlOption<V>, on: boolean): void => {
    if (!multiple) return onChange?.([option.value]);
    const current = value ?? options.map((o) => o.value);
    onChange?.(on ? [...current, option.value] : current.filter((v) => !sameValue(v, option.value)));
  };
  const type = multiple ? 'checkbox' : 'radio';
  const row: CSSProperties = { display: 'flex', alignItems: 'center', gap: 4, height: 18, whiteSpace: 'nowrap' };
  return (
    <Frame id={id} title={title} className={className} element={element} search={showSearch ? memberSearch : undefined}>
      <div role={multiple ? 'group' : 'radiogroup'} aria-label={title} style={{ overflowY: 'auto' }}>
        {all && (
          <label style={row}>
            <input type={type} name={name} checked={value === null} disabled={readOnly} onChange={() => onChange?.(null)} />
            {ALL_LABEL}
          </label>
        )}
        {options.map((o, i) => (matches === '' || o.label.toLowerCase().includes(matches)) && (
          <label key={i} style={row}>
            <input type={type} name={name} checked={chosen(o)} disabled={readOnly} onChange={(e) => toggle(o, e.target.checked)} />
            {o.label}
          </label>
        ))}
      </div>
    </Frame>
  );
}

export interface SliderControlProps extends ControlBase {
  readonly min: number;
  readonly max: number;
  readonly step?: number | undefined;
  readonly value: number;
  /**
   * Offer search on a titled filter slider.
   * Enter searches positions 1 through `max`; this is for a members slider.
   */
  readonly search?: boolean | undefined;
  /** The text shown for a value; default the number as written. */
  readonly format?: ((value: number) => string) | undefined;
  readonly onChange?: ((value: number) => void) | undefined;
}

/** A slider over a range of numbers, with the value shown above it. */
export function SliderControl({ id, title, kind, min, max, step = 1, value, search = false, format = String, onChange, className }: SliderControlProps): ReactElement {
  const element = useRef<HTMLDivElement>(null);
  const readout = format(value);
  const showSearch = showsMemberSearch(search, kind, title);
  const memberSearch = useMemberSearch();
  const selectMatch = (text: string): void => {
    if (text.trim() === '' || onChange === undefined) return;
    const match = text.toLowerCase();
    for (let i = 1; i <= max; i++) {
      if (format(i).toLowerCase().includes(match)) {
        onChange(i);
        return;
      }
    }
  };
  useControlProbe(id, element, () => ({
    kind, title: title ?? null, mode: 'slider', multiple: null, shownValue: null, members: [], readouts: [readout], search: showSearch,
  }));
  return (
    <Frame
      id={id}
      title={title}
      className={className}
      element={element}
      search={showSearch ? memberSearch : undefined}
      onSearchEnter={showSearch ? selectMatch : undefined}
    >
      <div>{readout}</div>
      <input
        type="range"
        aria-label={title}
        min={min}
        max={max}
        step={step}
        value={value}
        disabled={onChange === undefined}
        onChange={(e) => onChange?.(Number(e.target.value))}
        style={{ width: '100%', margin: 0 }}
      />
    </Frame>
  );
}

export interface RangeControlProps extends ControlBase {
  readonly min: number;
  readonly max: number;
  readonly step?: number | undefined;
  /** The range chosen, bounds included. */
  readonly value: readonly [number, number];
  readonly format?: ((value: number) => string) | undefined;
  readonly onChange?: ((value: readonly [number, number]) => void) | undefined;
}

/** A range of values (Tableau's range and date-range filter cards): both bounds shown, a slider for each. */
export function RangeControl({ id, title, kind, min, max, step = 1, value, format = String, onChange, className }: RangeControlProps): ReactElement {
  const element = useRef<HTMLDivElement>(null);
  const [low, high] = value;
  const readouts = [format(low), format(high)];
  useControlProbe(id, element, () => ({ kind, title: title ?? null, mode: 'slider', multiple: null, shownValue: null, members: [], readouts, search: false }));
  const disabled = onChange === undefined;
  const slider: CSSProperties = { width: '100%', margin: 0 };
  return (
    <Frame id={id} title={title} className={className} element={element}>
      <div style={{ display: 'flex', justifyContent: 'space-between', gap: 8 }}>
        <span>{readouts[0]}</span>
        <span>{readouts[1]}</span>
      </div>
      <input
        type="range"
        aria-label={`${title ?? ''} from`}
        min={min}
        max={max}
        step={step}
        value={low}
        disabled={disabled}
        onChange={(e) => onChange?.([Math.min(Number(e.target.value), high), high])}
        style={slider}
      />
      <input
        type="range"
        aria-label={`${title ?? ''} to`}
        min={min}
        max={max}
        step={step}
        value={high}
        disabled={disabled}
        onChange={(e) => onChange?.([low, Math.max(Number(e.target.value), low)])}
        style={slider}
      />
    </Frame>
  );
}

export interface TypeInControlProps extends ControlBase {
  /** The text shown. */
  readonly value: string;
  /** The kind of text box: a date picker for a date. */
  readonly type?: 'text' | 'number' | 'date' | 'datetime-local' | undefined;
  /** Shown while the box is empty (a wildcard filter's hint). */
  readonly placeholder?: string | undefined;
  /** Called with the text when the viewer commits it (Enter, or leaving the box); returns whether it is accepted. */
  readonly onChange?: ((value: string) => boolean) | undefined;
}

/** A text box; an entry that is not accepted is marked and kept for the viewer to correct. */
export function TypeInControl({ id, title, kind, value, type = 'text', placeholder, onChange, className }: TypeInControlProps): ReactElement {
  const element = useRef<HTMLDivElement>(null);
  const [draft, setDraft] = useState<string | null>(null);
  const [refused, setRefused] = useState(false);
  const text = draft ?? value;
  useControlProbe(id, element, () => ({ kind, title: title ?? null, mode: 'typeIn', multiple: null, shownValue: text, members: [], readouts: [], search: false }));
  const commit = (): void => {
    if (draft === null || onChange === undefined) return;
    const accepted = onChange(draft);
    setRefused(!accepted);
    if (accepted) setDraft(null);
  };
  return (
    <Frame id={id} title={title} className={className} element={element}>
      <input
        type={type}
        aria-label={title}
        aria-invalid={refused}
        value={text}
        placeholder={placeholder}
        readOnly={onChange === undefined}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => e.key === 'Enter' && commit()}
        style={{ ...FIELD, borderColor: refused ? '#c0392b' : '#cbcbcb' }}
      />
    </Frame>
  );
}

/** How a parameter control is drawn (Tableau's compact list, single value list, slider and type in). */
export type ParameterControlMode = 'dropdown' | 'list' | 'slider' | 'typeIn';

export interface ParameterControlProps<T extends InputType> {
  /** Stable id; the probe reports the control under it. */
  readonly id: string;
  /** The input it shows and sets, from `state/parameters.ts`. */
  readonly input: Input<T>;
  readonly mode: ParameterControlMode;
  /** The text shown for values that Tableau shows by an alias, as `[value, alias]` pairs. */
  readonly aliases?: readonly (readonly [InputValue<T>, string])[] | undefined;
  /** The title; default the parameter's caption. */
  readonly title?: string | undefined;
  readonly className?: string | undefined;
}

const NUMBER = new Intl.NumberFormat('en-US', { maximumFractionDigits: 6 });

/** A value as Tableau's automatic format shows it: numbers grouped by thousands, dates as month/day/year. */
export function displayValue(value: InputValue): string {
  if (typeof value === 'number' || typeof value === 'bigint') return NUMBER.format(value);
  if (typeof value === 'boolean') return value ? 'True' : 'False';
  const date = /^(\d{4})-(\d{2})-(\d{2})(?:T(\d{2}):(\d{2}):(\d{2}))?$/.exec(value);
  if (date === null) return value;
  const [, y, m, d, hh, mm, ss] = date;
  const day = `${Number(m)}/${Number(d)}/${y}`;
  if (hh === undefined) return day;
  const hour = Number(hh);
  return `${day} ${hour % 12 === 0 ? 12 : hour % 12}:${mm}:${ss} ${hour < 12 ? 'AM' : 'PM'}`;
}

/**
 * A parameter's value as Tableau shows it: its alias, else in the parameter's format, else
 * {@link displayValue}. Default the current value; what {@link useParameterLabel} draws, so a
 * test can expect the text a component shows without restating the format.
 */
export function parameterLabel<T extends InputType>(input: Input<T>, aliases: readonly (readonly [InputValue<T>, string])[] = [], value: InputValue<T> = input.get()): string {
  return aliases.find(([a]) => sameValue(a, value))?.[1] ?? input.format?.format(value) ?? displayValue(value);
}

/**
 * A parameter's current value as Tableau writes it in text (`<[Parameters].[P]>` in a title or a
 * text object): its alias, else in its format. The component re-renders when it changes.
 */
export function useParameterLabel<T extends InputType>(input: Input<T>, aliases: readonly (readonly [InputValue<T>, string])[] = []): string {
  const [value] = useInput(input);
  return parameterLabel(input, aliases, value);
}

/**
 * The state of a filter over members, in a title that names the filtered field: `All`, `None`,
 * one member, two joined by ` & `, three by commas (the app's own form), else the first three
 * and how many more. A member is its alias, else its value ungrouped. Re-renders when it changes.
 */
export function useFilterLabel(filter: Filter, aliases: readonly (readonly [Literal, string])[] = []): string {
  const [state] = useInput(filter);
  if (state.kind !== 'in') return state.kind === 'all' ? 'All' : state.kind === 'empty' ? 'None' : '';
  const labels = state.values.map((v) => aliases.find(([a]) => sameLiteral(a, v))?.[1] ?? (v.kind === 'null' ? 'Null' : String(v.value)));
  return labels.length > 3 ? `${labels.slice(0, 3).join(', ')} and ${labels.length - 3} more` : labels.join(labels.length === 3 ? ', ' : ' & ');
}

/** The value a viewer typed, in the input's type; `undefined` when it is not one. */
function parseTyped<T extends InputType>(type: T, text: string): InputValue<T> | undefined {
  const t = text.trim();
  switch (type) {
    case 'integer': {
      if (!/^[-+]?\d+$/.test(t.replaceAll(',', ''))) return undefined;
      const n = BigInt(t.replaceAll(',', ''));
      return (n >= BigInt(Number.MIN_SAFE_INTEGER) && n <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(n) : n) as InputValue<T>;
    }
    case 'real': {
      const n = Number(t.replaceAll(',', ''));
      return (t === '' || !Number.isFinite(n) ? undefined : n) as InputValue<T> | undefined;
    }
    case 'boolean':
      return (/^true$/i.test(t) ? true : /^false$/i.test(t) ? false : undefined) as InputValue<T> | undefined;
    case 'dateTime':
      return (t.length === 16 ? `${t}:00` : t) as InputValue<T>;
    default:
      return t as InputValue<T>;
  }
}

/** How a filter control is drawn (Tableau's drop-downs, lists, slider and type-in list). */
export type FilterControlMode = 'dropdown' | 'list' | 'slider' | 'typeIn';

export interface FilterControlProps {
  /** Stable id; the probe reports the control under it. */
  readonly id: string;
  /** The filter it shows and sets, from `state/filters.ts`. */
  readonly filter: Filter;
  readonly mode: FilterControlMode;
  /** Several members can be chosen (check boxes, a multi-value drop-down or type-in list). */
  readonly multiple?: boolean | undefined;
  /** Offer member search on a titled filter list or members slider. */
  readonly search?: boolean | undefined;
  /** The title; default the filtered field's caption. */
  readonly title?: string | undefined;
  /** The filtered field's formatter for non-null labels. The selected members stay in their original type. */
  readonly format?: Formatter | undefined;
  readonly className?: string | undefined;
  /**
   * For a member list: the query that lists the field's members (one field, `member`), sent
   * behind the sheets' queries. Absent, until it answers, or if it gives no members, the control
   * lists the members its saved and current states name.
   */
  readonly domain?: QueryDefinition<void, DomainRow> | undefined;
  /** The static Measure Names list. Its labels and order override `domain` and `format`. */
  readonly members?: readonly { readonly value: string; readonly label: string }[] | undefined;
  /** The control lists only the values other filters leave (Tableau's 'only relevant values'). */
  readonly relevant?: boolean | undefined;
}

/** A row of a filter control's domain query: one member of the filtered field. */
export interface DomainRow {
  readonly member: string | number | Date | null;
}

/** A member of a filter as Tableau shows it: {@link displayValue}, `Null` for null. */
export function memberLabel(literal: Literal): string {
  return literal.kind === 'null' ? 'Null' : displayValue(fromLiteral(literal.kind, literal));
}

/** The members a state names, in order: what it keeps or leaves out. */
function named(state: FilterPredicate): readonly Literal[] {
  return state.kind === 'in' || state.kind === 'notIn' ? state.values : [];
}

/** A range state's bound as a number a slider can take: a number, or a date's day (a date-time's second) since 1970. */
function position(literal: Literal | undefined): number | undefined {
  switch (literal?.kind) {
    case 'integer':
    case 'real':
      return Number(fromLiteral(literal.kind, literal));
    case 'date':
      return Date.parse(`${literal.value}T00:00:00Z`) / 86_400_000;
    case 'dateTime':
      return Date.parse(`${literal.value}Z`) / 1000;
    default:
      return undefined;
  }
}

/** The bound at a slider position, in the filter's type. */
function bound(type: ScalarType, at: number): Literal {
  if (type === 'date') return toLiteral(type, new Date(Math.round(at) * 86_400_000).toISOString().slice(0, 10));
  if (type === 'dateTime') return toLiteral(type, new Date(Math.round(at) * 1000).toISOString().slice(0, 19));
  return toLiteral(type, type === 'integer' ? Math.round(at) : at);
}

/**
 * The members a domain query lists, as literals of the filter's type, each once, in the order the
 * query returns them (its `ORDER BY`, in the model's collation); `undefined` when a value is not of
 * the type (the control then lists what its states name).
 */
export function domainMembers(type: ScalarType, rows: readonly DomainRow[]): Literal[] | undefined {
  const members: Literal[] = [];
  for (const { member } of rows) {
    const literal = domainLiteral(type, member);
    if (literal === undefined) return undefined;
    if (!members.some((m) => sameLiteral(m, literal))) members.push(literal);
  }
  return members;
}

/** A domain row's value as a literal of the type: a boolean comes as its text, a date as a UTC `Date`. */
function domainLiteral(type: ScalarType, value: DomainRow['member']): Literal | undefined {
  if (value === null) return { kind: 'null' };
  const iso = value instanceof Date && !Number.isNaN(value.getTime()) ? value.toISOString() : undefined;
  try {
    switch (type) {
      case 'boolean':
        return typeof value === 'string' && /^(true|false)$/i.test(value) ? { kind: 'boolean', value: value.toLowerCase() === 'true' } : undefined;
      case 'date':
        return iso === undefined ? undefined : toLiteral(type, iso.slice(0, 10));
      case 'dateTime':
        return iso === undefined ? undefined : toLiteral(type, iso.slice(0, 19));
      case 'integer':
      case 'real':
        return typeof value === 'number' ? toLiteral(type, value) : undefined;
      case 'string':
        return typeof value === 'string' ? toLiteral(type, value) : undefined;
    }
  } catch (error) {
    if (error instanceof InputValueError) return undefined;
    throw error;
  }
}

type RangeState = Extract<FilterPredicate, { kind: 'range' }>;

function rangeMembers(range: RangeState | undefined, listed: readonly Literal[] | undefined): Literal[] {
  const members = [...(listed ?? [])];
  for (const bound of [range?.min, range?.max]) {
    if (bound === undefined || members.some((member) => sameLiteral(member, bound))) continue;
    const at = listed === undefined ? -1 : members.findIndex((member) => member.kind !== 'null' && (bound.kind === 'null' || exceeds(member, bound)));
    members.splice(at < 0 ? members.length : at, 0, bound);
  }
  return members;
}

function memberRangeSelection(state: FilterPredicate, members: readonly Literal[], listed: readonly Literal[] | undefined): readonly string[] | null {
  if (state.kind === 'all') return null;
  let kept: readonly Literal[];
  if (state.kind === 'range') {
    const { min, max, keepNull } = state;
    const first = listed?.findIndex((member) => min !== undefined && sameLiteral(member, min)) ?? -1;
    const last = listed?.findIndex((member) => max !== undefined && sameLiteral(member, max)) ?? -1;
    kept = members.filter((member, index) => {
      if (member.kind === 'null') return keepNull === true;
      if (first >= 0 && last >= 0) return first <= index && index <= last;
      return (min === undefined || !exceeds(min, member)) && (max === undefined || !exceeds(member, max));
    });
  } else {
    kept = members.filter((member) => named(state).some((value) => sameLiteral(member, value)));
  }
  return listed !== undefined && kept.length === members.length ? null : kept.map(valueKey);
}

function memberRangeChoice(members: readonly Literal[], chosen: readonly string[] | null, relevant: boolean): FilterPredicate | string {
  if (chosen === null) return { kind: 'all' };
  if (chosen.length === 0) return { kind: 'empty' };
  const keys = new Set(chosen);
  const nonNull = members.filter((member) => member.kind !== 'null');
  const kept = nonNull.filter((member) => keys.has(valueKey(member)));
  const first = kept[0];
  const last = kept.at(-1);
  if (first === undefined || last === undefined) return { kind: 'in', values: [{ kind: 'null' }] };
  if (relevant) return 'Only (All), none or Null can be chosen here; the choice was not applied.';
  if (nonNull.indexOf(last) - nonNull.indexOf(first) + 1 !== kept.length) return 'Only consecutive members can be chosen here; the choice was not applied.';
  // A ranked filter compares the same bounds in byte order, not the domain's collation.
  const sameRun = nonNull.every((member) => keys.has(valueKey(member)) === (!exceeds(first, member) && !exceeds(member, last)));
  if (!sameRun) return 'These members cannot be chosen together here; the choice was not applied.';
  return { kind: 'range', min: first, max: last, ...(keys.has(valueKey({ kind: 'null' })) ? { keepNull: true } : {}) };
}

/**
 * A filter control: shows a filter of the app's store and sets it, so every query reading it
 * re-runs. A member list offers the members its `domain` query lists, with any member the saved
 * or current state names that it does not; without one, or until it answers, the members the
 * saved state names and any the state holds now. A range offers its bounds, or lists members
 * when its mode is a list or drop-down.
 */
export function FilterControl(props: FilterControlProps): ReactElement {
  const { filter, domain, mode } = props;
  if (props.members !== undefined || domain === undefined || filter.shape === 'measureRange' || (filter.shape === 'range' && mode !== 'dropdown' && mode !== 'list')) {
    return <FilterControlView {...props} listed={undefined} />;
  }
  return <ListedFilterControl {...props} domain={domain} />;
}

/** A member list whose members its domain query lists. */
function ListedFilterControl(props: FilterControlProps & { readonly domain: QueryDefinition<void, DomainRow> }): ReactElement {
  const answer = useQuery(props.domain);
  const type = props.filter.valueTypes[0] ?? 'string';
  const listed = useMemo(() => (answer.status === 'success' ? domainMembers(type, answer.rows) : undefined), [answer, type]);
  return <FilterControlView {...props} listed={listed} />;
}

function FilterControlView({
  id,
  filter,
  mode,
  multiple = false,
  search = false,
  title = filter.caption,
  format,
  className,
  listed,
  members: measureNames,
  relevant = false,
}: FilterControlProps & { readonly listed: readonly Literal[] | undefined }): ReactElement {
  const [state, set] = useInput(filter);
  const [refused, setRefused] = useState<{ text: string; state: FilterPredicate }>();
  const type = filter.valueTypes[0] ?? 'string';
  const base = { id, title, kind: 'filter', className } as const;
  const label = (member: Literal): string =>
    member.kind === 'null' || format === undefined ? memberLabel(member) : format.format(fromLiteral(member.kind, member));
  if (measureNames === undefined && (filter.shape === 'range' || filter.shape === 'measureRange')) {
    const saved = filter.default.kind === 'range' ? filter.default : undefined;
    const now = state.kind === 'range' ? state : saved;
    if (mode === 'list' || mode === 'dropdown') {
      const domain = listed?.length === 0 ? undefined : listed;
      const members = rangeMembers(domain === undefined ? saved : now, domain);
      const options = members.map((member) => ({ value: valueKey(member), label: label(member) }));
      const change = (keys: readonly string[] | null): void => {
        const choice = memberRangeChoice(members, keys, relevant);
        if (typeof choice === 'string') {
          setRefused({ text: choice, state });
        } else {
          set(choice);
          setRefused(undefined);
        }
      };
      return (
        <ControlNote.Provider value={refused !== undefined && refused.state === state ? refused.text : undefined}>
          <SelectControl
            {...base}
            mode={mode}
            multiple={multiple}
            search={search}
            options={options}
            value={memberRangeSelection(state, members, domain)}
            onChange={change}
          />
        </ControlNote.Provider>
      );
    }
    const [lowAt, highAt] = [position(now?.min), position(now?.max)];
    const min = position(saved?.min) ?? lowAt ?? highAt;
    const max = position(saved?.max) ?? highAt ?? lowAt;
    if (min === undefined || max === undefined) {
      return <RangeControl {...base} min={0} max={0} value={[0, 0]} format={() => ALL_LABEL} />;
    }
    const [low, high] = [lowAt ?? min, highAt ?? max];
    // A measure's bounds with no format of their own take the automatic format of the slider's
    // extent, as Tableau writes them (`117.407`, `125.040` over a range of 7.6).
    const automatic =
      format === undefined && filter.shape === 'measureRange' && (type === 'real' || type === 'integer')
        ? automaticNumberFormat([Math.min(min, low), Math.max(max, high)], type === 'real')
        : undefined;
    // A bound the state leaves open stays open until it is moved.
    const change = ([from, to]: readonly [number, number]): void =>
      set({
        kind: 'range',
        ...(now?.min !== undefined || from !== low ? { min: bound(type, from) } : {}),
        ...(now?.max !== undefined || to !== high ? { max: bound(type, to) } : {}),
        ...(now?.keepNull === true ? { keepNull: true } : {}),
      });
    const boundLabel = (at: number): string => {
      const held = at === low ? now?.min : at === high ? now?.max : undefined;
      const literal = held ?? bound(type, at);
      return automatic !== undefined && (literal.kind === 'real' || literal.kind === 'integer')
        ? automatic.format(Number(fromLiteral(literal.kind, literal)))
        : label(literal);
    };
    const step = type === 'real' ? (Math.max(max, high) - Math.min(min, low)) / 100 || 1 : 1;
    return <RangeControl {...base} min={Math.min(min, low)} max={Math.max(max, high)} step={step} value={[low, high]} format={boundLabel} onChange={change} />;
  }
  const members: Literal[] = [];
  if (measureNames === undefined) {
    for (const literal of [...(listed ?? []), ...named(filter.default), ...named(state)]) {
      if (!members.some((m) => sameLiteral(m, literal))) members.push(literal);
    }
  }
  const options = measureNames ?? members.map((m) => ({ value: valueKey(m), label: label(m) }));
  const literalOf = (key: string): Literal => members.find((m) => valueKey(m) === key) as Literal;
  const holds = (m: Literal): boolean => named(state).some((v) => sameLiteral(v, m));
  const domainIds = measureNames?.map((member) => member.value);
  const selection = domainIds === undefined ? undefined : measureNamesState(state, domainIds);
  const chosen = selection === undefined
    ? state.kind === 'all' ? null : members.filter((m) => (state.kind === 'notIn' ? !holds(m) : holds(m))).map(valueKey)
    : selection.kind === 'all' ? null : selection.kind === 'in' ? selection.values.map((v) => v.value) : [];
  const exclude = filter.default.kind === 'notIn';
  const change = (keys: readonly string[] | null): void => {
    if (keys === null) return set({ kind: 'all' });
    if (domainIds !== undefined) {
      return set(measureNamesState({ kind: 'in', values: keys.map((value) => ({ kind: 'string', value })) }, domainIds));
    }
    if (!exclude) return set(keys.length === 0 ? { kind: 'empty' } : { kind: 'in', values: keys.map(literalOf) });
    const left = members.filter((m) => !keys.includes(valueKey(m)));
    set(left.length === 0 ? { kind: 'all' } : { kind: 'notIn', values: left });
  };
  if (mode === 'slider') {
    const index = chosen === null ? 0 : options.findIndex((o) => o.value === chosen[0]) + 1;
    return (
      <SliderControl
        {...base}
        min={0}
        max={options.length}
        value={index}
        search={search}
        format={(i) => (i === 0 ? (measureNames !== undefined && chosen?.length === 0 ? NONE_LABEL : ALL_LABEL) : (options[i - 1]?.label ?? ''))}
        onChange={(i) => change(i === 0 ? null : [options[i - 1]!.value])}
      />
    );
  }
  if (mode === 'typeIn') {
    const shown =
      chosen === null
        ? ''
        : measureNames !== undefined && chosen.length === 0
          ? NONE_LABEL
          : options
            .filter((o) => chosen.includes(o.value))
            .map((o) => o.label)
            .join(', ');
    return (
      <TypeInControl
        {...base}
        value={shown}
        onChange={(typed) => {
          const labels = typed
            .split(',')
            .map((t) => t.trim())
            .filter((t) => t !== '');
          const keys = labels.map((l) => options.find((o) => o.label === l)?.value);
          if (keys.some((k) => k === undefined) || (!multiple && keys.length > 1)) return false;
          change(keys.length === 0 ? null : (keys as string[]));
          return true;
        }}
      />
    );
  }
  return <SelectControl {...base} mode={mode} multiple={multiple} search={search} options={options} value={chosen} onChange={change} />;
}

/**
 * A parameter control: shows an input of the app's store and sets it, so every query reading it
 * re-runs. While the value it shows is refused (a parameter whose opening value the model did not
 * give), it says why.
 */
export function ParameterControl<T extends InputType>(props: ParameterControlProps<T>): ReactElement {
  const { input } = props;
  const refusal = useSyncExternalStore(input.subscribe, input.refusal, input.refusal);
  return (
    <ControlNote.Provider value={refusal}>
      <ParameterField {...props} />
    </ControlNote.Provider>
  );
}

function ParameterField<T extends InputType>({
  id,
  input,
  mode,
  aliases = [],
  title = input.caption,
  className,
}: ParameterControlProps<T>): ReactElement {
  const [value, set] = useInput(input);
  const domain = input.domain;
  const label = (v: InputValue<T>): string => parameterLabel(input, aliases, v);
  const options = domain.kind === 'list' ? domain.values.map((v) => ({ value: v, label: label(v) })) : [];
  const base = { id, title, kind: 'parameter', className } as const;
  if (mode === 'dropdown' || mode === 'list') {
    return <SelectControl {...base} mode={mode} options={options} value={[value]} onChange={(chosen) => chosen?.[0] !== undefined && set(chosen[0])} />;
  }
  if (mode === 'slider' && domain.kind === 'list') {
    const index = options.findIndex((o) => sameValue(o.value, value));
    return (
      <SliderControl
        {...base}
        min={0}
        max={options.length - 1}
        value={index}
        format={(i) => options[i]?.label ?? label(value)}
        onChange={(i) => set(options[i]!.value)}
      />
    );
  }
  if (
    mode === 'slider' &&
    domain.kind === 'range' &&
    domain.min !== undefined &&
    domain.max !== undefined &&
    (input.type === 'integer' || input.type === 'real')
  ) {
    return (
      <SliderControl
        {...base}
        min={Number(domain.min)}
        max={Number(domain.max)}
        step={domain.step === undefined ? undefined : Number(domain.step)}
        value={Number(value)}
        format={(n) => label((input.type === 'integer' ? Math.round(n) : n) as InputValue<T>)}
        onChange={(n) => set((input.type === 'integer' ? Math.round(n) : n) as InputValue<T>)}
      />
    );
  }
  const type = input.type === 'date' ? 'date' : input.type === 'dateTime' ? 'datetime-local' : 'text';
  const text = type === 'text' ? label(value) : String(value);
  return (
    <TypeInControl
      {...base}
      type={type}
      value={text}
      onChange={(typed) => {
        const parsed = parseTyped(input.type, typed);
        if (parsed === undefined) return false;
        try {
          set(parsed);
          return true;
        } catch (error) {
          if (error instanceof InputValueError) return false;
          throw error;
        }
      }}
    />
  );
}
