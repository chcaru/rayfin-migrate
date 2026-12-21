import { createContext } from 'react';
import { ExactNumber } from '../exact.js';
import type { ProbeRect } from '../probe.js';
import type { FieldValue, FilterTerm } from '../records.js';
import { unsupportedRichText } from './richText.js';
import type { FormDataMode, FormPermissions, FormStore, FormView, FormWindow } from './store.js';

/** A recorded cell, including its type when the browser value must be serialized as text. */
export type ProbeFormCell =
  | { readonly kind: 'null' }
  | { readonly kind: 'boolean'; readonly value: boolean }
  | { readonly kind: 'text' | 'dateTime'; readonly value: string }
  | { readonly kind: 'number'; readonly decimal: string; readonly scale: number };

export interface ProbeFormControl {
  readonly id: string;
  readonly kind: string;
  /** One-based position, only for a repeated detail. */
  readonly record?: number;
  /** CSS pixels from the control's section or datasheet row. */
  readonly rect: ProbeRect | null;
  readonly text: string | null;
  readonly value: string | null;
  readonly valueStatus?: 'unsupportedRichText';
  readonly visible: boolean;
  readonly enabled: boolean;
  readonly locked: boolean;
  readonly field?: string;
  readonly list?: string;
  readonly listEntity?: string;
  readonly boundColumn?: number;
  readonly columnCount?: number;
  readonly tabStop?: boolean;
  readonly decimals?: number;
  readonly limitToList?: boolean;
  readonly linkMaster?: string;
  readonly linkChild?: string;
  readonly optionValue?: string;
  readonly rows?: readonly (readonly ProbeFormCell[])[];
}

export interface ProbeForm {
  readonly id: string;
  readonly view: FormView;
  readonly window: FormWindow;
  readonly key: readonly { readonly field: string; readonly value: ProbeFormCell }[];
  readonly position: number;
  readonly count: number;
  readonly dirty: false;
  readonly isNew: false;
  readonly permissions: Required<FormPermissions>;
  readonly size: { readonly width: number; readonly height: number };
  readonly controls: readonly ProbeFormControl[];
  readonly status: 'loading' | 'ready' | 'error';
  readonly error?: string;
  readonly updatable: boolean;
  readonly navigationButtons: boolean;
  readonly recordSelectors: boolean;
  readonly pagesRead: number;
  readonly instance: number | null;
  /** Id of the containing control, if the form is embedded. */
  readonly hostControl?: string;
  /** Actual columns and row heights, present only for a rendered datasheet. */
  readonly datasheet?: {
    readonly columns: readonly { readonly id: string; readonly width: number }[];
    readonly rows: readonly { readonly record: number; readonly height: number }[];
  };
  /** The records in the page's current row window, including fields not drawn by a control. */
  readonly records: {
    readonly first: number;
    readonly rows: readonly Readonly<Record<string, ProbeFormCell>>[];
  };
}

export interface ProbeFormOpenOptions {
  /** Recorded inside sizes in twips, by form id. */
  readonly sizes?: Readonly<Record<string, { readonly width: number; readonly height: number }>>;
  readonly dataMode?: Exclude<FormDataMode, 'add'>;
}

/** A fixture drive uses the same open and movement actions as the rendered forms. */
export interface ProbeFormDriver {
  open(id: string, at?: readonly { readonly field: string; readonly value: ProbeFormCell }[], options?: ProbeFormOpenOptions): number;
  goTo(id: string, position: number, hostControl?: string | null, instance?: number): Promise<void>;
}

type OpenForm = (id: string, at: readonly FilterTerm[], options: ProbeFormOpenOptions) => number;

interface FormProbeEntry {
  readonly element: HTMLElement;
  readonly store: FormStore;
  readonly view: FormView;
  readonly window: FormWindow;
}

export const FormProbeSizes = createContext<ProbeFormOpenOptions['sizes']>(undefined);

const entries = new Set<FormProbeEntry>();
const openers = new Set<OpenForm>();
const FORM = '[data-rfm-form]';
const CONTROL = '[data-rfm-control]';
const FIELDS = '[data-rfm-values]';
let enabled = false;

export function setFormProbeEnabled(on: boolean): void {
  enabled = on;
  if (!on) {
    entries.clear();
    openers.clear();
  }
}

export function registerFormProbe(entry: FormProbeEntry): () => void {
  if (!enabled) return () => {};
  entries.add(entry);
  return () => { entries.delete(entry); };
}

export function registerFormOpener(open: OpenForm): () => void {
  if (!enabled) return () => {};
  openers.add(open);
  return () => { openers.delete(open); };
}

function numberCell(value: number): ProbeFormCell {
  const [coefficient = '', exponent = '0'] = String(value).split('e');
  const [integer = '', fraction = ''] = coefficient.replace(/^-/, '').split('.');
  const digits = integer + fraction;
  const point = integer.length + Number(exponent);
  const whole = point <= 0 ? '0' : digits.slice(0, point).padEnd(point, '0');
  const remainder = point < 0 ? '0'.repeat(-point) + digits : digits.slice(point);
  const decimal = (value < 0 ? '-' : '') + whole + (remainder.length ? `.${remainder}` : '');
  return { kind: 'number', decimal, scale: remainder.length };
}

export function formProbeCell(value: FieldValue): ProbeFormCell {
  if (value === null) return { kind: 'null' };
  if (value instanceof ExactNumber) return { kind: 'number', ...value.toJSON() };
  if (value instanceof Date) {
    return { kind: 'dateTime', value: value.toISOString().replace(/(?:\.000)?Z$/u, '') };
  }
  if (typeof value === 'number') return numberCell(value);
  if (typeof value === 'boolean') return { kind: 'boolean', value };
  return { kind: 'text', value };
}

function openValue(cell: ProbeFormCell): FieldValue {
  switch (cell.kind) {
    case 'null': return null;
    case 'number': return ExactNumber.fromJSON(cell);
    case 'dateTime': return new Date(`${cell.value}Z`);
    default: return cell.value;
  }
}

function visible(entry: FormProbeEntry): boolean {
  return entry.element.isConnected && !entry.element.closest('[hidden]');
}

function hostControl(entry: FormProbeEntry): string | undefined {
  return entry.element.parentElement?.closest<HTMLElement>('[data-rfm-control-kind="subform"]')?.dataset.rfmControl;
}

function instanceId(entry: FormProbeEntry): number | null {
  const raw = entry.element.closest<HTMLElement>('[data-rfm-window-instance]')?.dataset.rfmWindowInstance;
  return raw === undefined ? null : Number(raw);
}

export const formProbeDriver: ProbeFormDriver = {
  open(id, at = [], options = {}) {
    const open = [...openers].at(-1);
    if (!open) throw new Error('No form window is registered');
    return open(id, at.map(({ field, value }) => ({ field, equals: openValue(value) })), options);
  },
  async goTo(id, position, host, window) {
    const entry = [...entries].findLast((instance) => visible(instance)
      && instance.store.definition.id === id && (host === undefined || (hostControl(instance) ?? null) === host)
      && (window === undefined || instanceId(instance) === window));
    if (!entry) throw new Error(`Form ${JSON.stringify(id)} is not open`);
    await entry.store.goTo(position);
  },
};

function rect(node: HTMLElement, form: HTMLElement): ProbeRect | null {
  if (node.getClientRects().length === 0) return null;
  const box = node.getBoundingClientRect();
  const container = node.closest('[data-rfm-form-section], tr[data-rfm-form-record]') ?? form;
  const origin = container.getBoundingClientRect();
  return { x: box.left - origin.left, y: box.top - origin.top, width: box.width, height: box.height };
}

function containerText(node: Element): string {
  return [...node.childNodes].map((child) => {
    if (child instanceof Element) return child.matches(FORM) ? '' : containerText(child);
    return child.nodeType === Node.TEXT_NODE ? child.textContent : '';
  }).join('');
}

function control(
  node: HTMLElement, form: HTMLElement, lists: ReadonlyMap<string | undefined, HTMLDataListElement>,
  child: FormProbeEntry | undefined,
): ProbeFormControl {
  const { rfmControl = '', rfmControlKind = '', rfmRecord, rfmField, rfmList, rfmListEntity, rfmBoundColumn,
    rfmLinkMaster, rfmLinkChild, rfmOptionValue, rfmValue, rfmLocked, rfmColumnCount, rfmTabStop,
    rfmDecimals, rfmLimitToList, rfmRichText, rfmValueStatus } = node.dataset;
  const list = lists.get(node.id);
  const input = node instanceof HTMLInputElement || node instanceof HTMLTextAreaElement;
  const checked = rfmControlKind === 'optionGroup'
    ? [...node.querySelectorAll<HTMLInputElement>('input[type="radio"]:checked')].find((radio) => radio.closest('[role="radiogroup"]') === node)
    : undefined;
  const text = rfmControlKind === 'optionGroup' ? (checked?.value ?? '')
    : input && rfmControlKind !== 'optionButton' ? node.value
      : rfmControlKind === 'subform' ? containerText(node)
        : rfmControlKind === 'commandButton' ? node.querySelector('img')?.alt ?? node.textContent
          : rfmControlKind === 'label' || rfmRichText === 'true' ? node.textContent
            : node.innerText ?? node.textContent;
  const fields = child?.store.definition.source?.entity.fields;
  const rows = list
    ? [...list.querySelectorAll<HTMLOptionElement>(FIELDS)].map((option) => JSON.parse(option.dataset.rfmValues ?? '[]') as ProbeFormCell[])
    : child && fields ? child.store.state.rows.map((row) => fields.map(({ name }) => {
      const value = Object.hasOwn(row, name) ? row[name] : undefined;
      if (value === undefined) throw new Error('Subform row is missing a field');
      return formProbeCell(value);
    })) : undefined;
  return {
    id: rfmControl, kind: rfmControlKind,
    ...(rfmRecord ? { record: Number(rfmRecord) } : {}),
    rect: rect(node, form),
    text,
    value: rfmControlKind === 'optionGroup' ? (checked?.value ?? null) : rfmValue ?? null,
    ...(rfmValueStatus === unsupportedRichText ? { valueStatus: unsupportedRichText } : {}),
    visible: !node.closest('[hidden]') && getComputedStyle(node).visibility !== 'hidden',
    enabled: !node.matches(':disabled, [aria-disabled="true"], [data-rfm-enabled="false"]'),
    locked: rfmLocked === 'true',
    ...(rfmField === undefined ? {} : { field: rfmField }),
    ...(rfmList === undefined ? {} : { list: rfmList }),
    ...(rfmListEntity === undefined ? {} : { listEntity: rfmListEntity }),
    ...(rfmBoundColumn === undefined ? {} : { boundColumn: Number(rfmBoundColumn) }),
    ...(rfmColumnCount === undefined ? {} : { columnCount: Number(rfmColumnCount) }),
    ...(rfmTabStop === undefined ? {} : { tabStop: rfmTabStop === 'true' }),
    ...(rfmDecimals === undefined ? {} : { decimals: Number(rfmDecimals) }),
    ...(rfmLimitToList === undefined ? {} : { limitToList: rfmLimitToList === 'true' }),
    ...(rfmLinkMaster === undefined ? {} : { linkMaster: rfmLinkMaster }),
    ...(rfmLinkChild === undefined ? {} : { linkChild: rfmLinkChild }),
    ...(rfmOptionValue === undefined ? {} : { optionValue: rfmOptionValue }),
    ...(rows === undefined ? {} : { rows }),
  };
}

export function readProbeForms(): ProbeForm[] {
  const connected = [...entries].filter(visible).sort((a, b) => a.element === b.element ? 0
    : a.element.compareDocumentPosition(b.element) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1);
  const embedded = new Map(connected.map((entry) => [
    entry.element.parentElement?.closest('[data-rfm-control-kind="subform"]'), entry,
  ]));
  return connected.map((entry) => {
    const { element, store: { definition, state, permissions }, view, window } = entry;
    const owned = <T extends HTMLElement>(selector: string): T[] =>
      [...element.querySelectorAll<T>(selector)].filter((node) => node.closest(FORM) === element);
    const lists = new Map(owned<HTMLDataListElement>('datalist[data-rfm-list-for]').map((list) => [list.dataset.rfmListFor, list]));
    const inside = element.getBoundingClientRect();
    const host = hostControl(entry);
    const scope = element.parentElement?.closest<HTMLElement>('[data-rfm-form-scope]');
    const issue = state.error?.message ?? owned('[data-rfm-list-error]')[0]?.dataset.rfmListError
      ?? scope?.querySelector(':scope > [data-rfm-form-error]')?.textContent ?? undefined;
    const pending = scope?.dataset.rfmFormLoading === 'true' || owned('[data-rfm-list-loading="true"]').length > 0;
    const datasheet = owned('table[data-rfm-datasheet]')[0];
    return {
      id: definition.id, view, window, key: state.key.map(({ field, equals }) => ({ field, value: formProbeCell(equals) })),
      position: state.position, count: state.count, dirty: false, isNew: false, permissions,
      size: { width: inside.width, height: inside.height },
      controls: owned<HTMLElement>(CONTROL).map((node) => control(node, element, lists, embedded.get(node))),
      status: issue !== undefined ? 'error' : pending ? 'loading' : state.status,
      ...(issue === undefined ? {} : { error: issue }),
      updatable: definition.source?.updatable ?? false,
      navigationButtons: owned('nav[aria-label="Records"]').length > 0,
      recordSelectors: element.dataset.rfmRecordSelectors === 'true',
      pagesRead: state.reads,
      instance: instanceId(entry),
      ...(host === undefined ? {} : { hostControl: host }),
      ...(datasheet ? { datasheet: {
        columns: owned('[data-rfm-datasheet-column]').filter((node) => node.closest('table') === datasheet)
          .map((node) => ({ id: node.dataset.rfmDatasheetColumn ?? '', width: node.getBoundingClientRect().width })),
        rows: owned('tr[data-rfm-form-record]').filter((node) => node.closest('table') === datasheet)
          .map((node) => ({ record: Number(node.dataset.rfmFormRecord), height: node.getBoundingClientRect().height })),
      } } : {}),
      records: {
        first: state.first,
        rows: state.rows.map((row) => Object.fromEntries(Object.entries(row).map(([field, value]) => [field, formProbeCell(value)]))),
      },
    };
  });
}
