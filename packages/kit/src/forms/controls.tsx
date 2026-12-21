import {
  createContext, useContext, useEffect, useId, useMemo, useState,
  type CSSProperties, type ReactElement, type ReactNode,
} from 'react';
import type { Formatter } from '../format.js';
import { compareFieldValues, type FieldValue, type FilterTerm, type RecordRow } from '../records.js';
import { ImageZone, type ImageZoneProps } from '../text.js';
import type { DefinedList } from './lists.js';
import { formProbeCell } from './probe.js';
import { richTextPlain, unavailableRichText, unsupportedRichText } from './richText.js';
import { formLink, type FormOpen, type FormReaders } from './store.js';

export interface FormRowContext {
  readonly row: RecordRow | null;
  readonly position: number;
  readonly widthDelta: number;
  readonly heightDelta: number;
  readonly revision: number;
  readonly lists?: Map<DefinedList, Promise<readonly (readonly FieldValue[])[]>>;
}

export const FormRow = createContext<FormRowContext>({
  row: null, position: 0, widthDelta: 0, heightDelta: 0, revision: 0,
});

export interface FormControlProps {
  readonly id: string;
  readonly rect: readonly [left: number, top: number, width: number, height: number];
  readonly anchor?: {
    readonly horizontal: 'left' | 'right' | 'both';
    readonly vertical: 'top' | 'bottom' | 'both';
  };
  readonly visible?: boolean;
  readonly enabled?: boolean;
  readonly locked?: boolean;
  readonly tabIndex?: number;
  readonly tabStop?: boolean;
  readonly style?: CSSProperties;
  readonly tip?: string;
}

interface BindingProps {
  readonly field?: string;
  readonly value?: FieldValue | ((row: RecordRow | null) => FieldValue);
}

function boundValue(row: RecordRow | null, { field, value }: BindingProps): FieldValue {
  if (typeof value === 'function') return value(row);
  if (!row || field === undefined) return value ?? null;
  const cell = Object.hasOwn(row, field) ? row[field] : undefined;
  if (cell === undefined) throw new Error(`Form record is missing field ${JSON.stringify(field)}`);
  return cell;
}

function bound(props: BindingProps): boolean {
  return props.field !== undefined || props.value !== undefined;
}

export function shownValue(value: FieldValue): string {
  return value === null ? '' : value instanceof Date ? value.toISOString() : String(value);
}

export function twips(value: number): number {
  return value / 15;
}

function controlElement(props: FormControlProps, kind: string, context: FormRowContext) {
  const [left, top, width, height] = props.rect;
  const horizontal = props.anchor?.horizontal;
  const vertical = props.anchor?.vertical;
  return {
    id: context.position > 0 ? `${props.id}-${context.position}` : props.id,
    'data-rfm-control': props.id,
    'data-rfm-control-kind': kind,
    'data-rfm-record': context.position || undefined,
    'data-rfm-enabled': props.enabled !== false,
    'data-rfm-locked': props.locked === true,
    'data-rfm-tab-stop': props.tabStop,
    'data-rfm-visible': props.visible !== false,
    title: props.tip,
    style: {
      ...props.style,
      position: 'absolute',
      boxSizing: 'border-box',
      left: twips(left + (horizontal === 'right' ? context.widthDelta : 0)),
      top: twips(top + (vertical === 'bottom' ? context.heightDelta : 0)),
      width: twips(Math.max(0, width + (horizontal === 'both' ? context.widthDelta : 0))),
      height: twips(Math.max(0, height + (vertical === 'both' ? context.heightDelta : 0))),
      visibility: props.visible === false ? 'hidden' : undefined,
    } satisfies CSSProperties,
  };
}

function tab(props: FormControlProps): number | undefined {
  return props.tabStop === false ? -1 : props.tabIndex;
}

function partId(id: string | undefined, position: number): string | undefined {
  return id === undefined ? undefined : position ? `${id}-${position}` : id;
}

export function FormLabel(props: FormControlProps & { readonly caption: string; readonly for?: string }): ReactElement {
  const context = useContext(FormRow);
  return <label {...controlElement(props, 'label', context)} htmlFor={partId(props.for, context.position)}>{props.caption}</label>;
}

export interface FormTextBoxProps extends FormControlProps, BindingProps {
  readonly format?: Formatter;
  readonly decimals?: number;
  readonly mask?: string;
  readonly richText?: boolean;
  readonly hyperlink?: boolean;
  readonly datePicker?: boolean;
  readonly scrollBar?: boolean;
  readonly onClick?: () => void;
}

export function FormTextBox(props: FormTextBoxProps): ReactElement {
  const context = useContext(FormRow);
  const value = boundValue(context.row, props);
  const hasBinding = bound(props);
  const rich = hasBinding && props.richText === true;
  const attrs = {
    ...controlElement(props, 'textBox', context),
    'data-rfm-field': props.field,
    'data-rfm-format': props.format?.id,
    'data-rfm-decimals': props.decimals,
    'data-rfm-mask': props.mask,
    'data-rfm-rich-text': props.richText,
    'data-rfm-hyperlink': props.hyperlink,
    'data-rfm-date-picker': props.datePicker,
    tabIndex: tab(props),
    onClick: props.onClick,
  };
  if (rich) {
    const text = richTextPlain(value);
    const failed = text === null;
    return <output {...attrs} data-rfm-readonly="true" data-rfm-value-status={failed ? unsupportedRichText : undefined}
      aria-disabled={props.enabled === false || undefined} aria-invalid={failed || undefined}
      role={failed ? 'alert' : undefined} tabIndex={props.enabled === false ? undefined : attrs.tabIndex ?? 0}
      onClick={props.enabled === false ? undefined : attrs.onClick}
      style={{ ...attrs.style, whiteSpace: 'pre-wrap', overflow: props.scrollBar ? 'auto' : 'hidden' }}>
      {text ?? unavailableRichText}
    </output>;
  }
  const text = props.format?.format(value) ?? shownValue(value);
  const readOnly = hasBinding || props.locked === true;
  const field = {
    ...attrs, ...(readOnly ? { value: text } : { defaultValue: text }),
    'data-rfm-value': shownValue(value), disabled: props.enabled === false, readOnly,
  };
  return props.scrollBar ? <textarea {...field} /> : <input {...field} type="text" />;
}

export interface FormComboBoxProps extends FormControlProps, BindingProps {
  readonly list: DefinedList;
  readonly readers: FormReaders;
}

interface ListState {
  readonly rows: readonly (readonly FieldValue[])[];
  readonly loading: boolean;
  readonly error?: string;
}

export function useList(list: DefinedList, readers: FormReaders, { revision, lists }: FormRowContext): ListState {
  const [state, setState] = useState<({ readonly request: object } & ListState) | null>(null);
  const request = useMemo(() => ({ list, readers, revision, lists }), [list, readers, revision, lists]);
  useEffect(() => {
    let live = true;
    const reading = request.lists?.get(request.list) ?? request.list.read(request.readers);
    request.lists?.set(request.list, reading);
    void reading.then(
      (rows) => { if (live) setState({ request, rows, loading: false }); },
      (error: unknown) => { if (live) setState({ request, rows: [], loading: false, error: error instanceof Error ? error.message : 'List read failed' }); },
    );
    return () => { live = false; };
  }, [request]);
  return state?.request === request ? state : { rows: [], loading: true };
}

export function FormComboBox(props: FormComboBoxProps): ReactElement {
  const context = useContext(FormRow);
  const value = boundValue(context.row, props);
  const { rows, loading, error } = useList(props.list, props.readers, context);
  const listId = useId();
  const { boundColumn, columns, widths = [], limitToList = false, source } = props.list.definition;
  const [input, setInput] = useState<string | null>(null);
  const readOnly = bound(props) || props.locked === true;
  const displayed = props.list.shown(rows, value);
  const choices = rows.map((row, i) => props.list.shown([row], boundColumn === 0 ? 0 : props.list.bound(row, i)));
  return (
    <>
      <input
        {...controlElement(props, 'comboBox', context)}
        type="text"
        data-rfm-field={props.field}
        data-rfm-list={props.list.definition.id}
        data-rfm-list-entity={source.kind === 'entity' ? source.entity.id : undefined}
        data-rfm-list-error={error}
        data-rfm-list-loading={loading}
        data-rfm-bound-column={boundColumn}
        data-rfm-column-count={columns}
        data-rfm-limit-to-list={limitToList}
        data-rfm-value={shownValue(value)}
        aria-invalid={error !== undefined || (!readOnly && limitToList && input !== null && input !== '' && !choices.includes(input))}
        list={readOnly ? undefined : listId}
        tabIndex={tab(props)}
        disabled={props.enabled === false}
        readOnly={readOnly}
        value={readOnly ? displayed : input ?? displayed}
        onChange={readOnly ? undefined : (event) => setInput(event.currentTarget.value)}
      />
      <datalist id={listId} data-rfm-list-for={partId(props.id, context.position)}>
        {rows.map((row, i) => (
          <option key={i} value={choices[i] ?? ''} data-rfm-values={JSON.stringify(row.map(formProbeCell))} data-rfm-widths={widths.join(';')} />
        ))}
      </datalist>
    </>
  );
}

export interface FormButtonProps extends FormControlProps {
  readonly caption?: string;
  readonly picture?: string;
  readonly isDefault?: boolean;
  readonly onClick?: () => void;
}

export function FormButton(props: FormButtonProps): ReactElement {
  const context = useContext(FormRow);
  return (
    <button
      {...controlElement(props, 'commandButton', context)}
      type="button"
      disabled={props.enabled === false}
      tabIndex={tab(props)}
      data-rfm-default={props.isDefault === true}
      onClick={props.onClick}
    >
      {props.picture ? <img src={props.picture} alt={props.caption ?? ''} style={{ maxWidth: '100%', maxHeight: '100%' }} /> : props.caption}
    </button>
  );
}

export interface FormImageProps extends FormControlProps {
  readonly src: string;
  readonly alt?: string;
  readonly sizeMode?: 'clip' | 'stretch' | 'zoom';
  readonly alignment?: ImageZoneProps['alignment'];
}

export function FormImage(props: FormImageProps): ReactElement {
  const context = useContext(FormRow);
  const attributes = controlElement(props, 'image', context);
  return (
    <div {...attributes}>
      <ImageZone id={props.id} src={props.src} alt={props.alt ?? ''} alignment={props.alignment}
        fit={props.sizeMode === 'clip' ? 'none' : props.sizeMode === 'stretch' ? 'stretch' : 'fit'}
        width={attributes.style.width} height={attributes.style.height}
      />
    </div>
  );
}

export function FormRectangle(props: FormControlProps): ReactElement {
  const context = useContext(FormRow);
  return <div {...controlElement(props, 'rectangle', context)} aria-hidden="true" />;
}

export interface FormSubformProps extends FormControlProps {
  readonly form?: (open: FormOpen) => ReactNode;
  readonly link?: { readonly master: readonly string[]; readonly child: readonly string[] };
  readonly filter?: readonly FilterTerm[];
}

export function FormSubform(props: FormSubformProps): ReactElement {
  const context = useContext(FormRow);
  const { link, filter } = props;
  const open = useMemo<FormOpen>(() => {
    const linked = link ? formLink(context.row, link.master, link.child) : {};
    return { ...linked, filter: [...linked.filter ?? [], ...filter ?? []] };
  }, [context.row, link, filter]);
  const attributes = controlElement(props, 'subform', context);
  return (
    <div {...attributes} style={{ ...attributes.style, overflow: 'auto' }}
      data-rfm-link-master={link?.master.join(';')} data-rfm-link-child={link?.child.join(';')}>
      {props.form?.(open)}
    </div>
  );
}

const Options = createContext<{
  readonly name: string;
  readonly value: FieldValue;
  readonly enabled: boolean;
  readonly readOnly: boolean;
  readonly select: (value: FieldValue) => void;
} | null>(null);

export interface FormOptionGroupProps extends FormControlProps, BindingProps {
  readonly default?: FieldValue;
  readonly children?: ReactNode;
}

export function FormOptionGroup(props: FormOptionGroupProps): ReactElement {
  const context = useContext(FormRow);
  const name = useId();
  const [selected, select] = useState(props.default ?? null);
  const readOnly = bound(props) || props.locked === true;
  const value = bound(props) ? boundValue(context.row, props) : selected;
  const group = { name, value, readOnly, select, enabled: props.enabled !== false };
  return (
    <div {...controlElement(props, 'optionGroup', context)} data-rfm-field={props.field} role="radiogroup" aria-readonly={readOnly}>
      <Options.Provider value={group}>{props.children}</Options.Provider>
    </div>
  );
}

export function FormOptionButton(props: FormControlProps & { readonly value: FieldValue }): ReactElement {
  const context = useContext(FormRow);
  const group = useContext(Options);
  const readOnly = props.locked === true || group?.readOnly === true;
  const value = shownValue(props.value);
  const attributes = controlElement(props, 'optionButton', context);
  return (
    <input
      {...attributes}
      type="radio"
      style={{ ...attributes.style, margin: 0 }}
      name={group?.name}
      data-rfm-option-value={value}
      value={value}
      checked={group ? compareFieldValues(group.value, props.value) === 0 : undefined}
      readOnly={readOnly}
      disabled={props.enabled === false || group?.enabled === false}
      tabIndex={tab(props)}
      onClick={readOnly ? (event) => event.preventDefault() : undefined}
      onChange={() => { if (!readOnly) group?.select(props.value); }}
    />
  );
}

export interface FormResidueProps extends FormControlProps {
  readonly item: string;
  readonly code: string;
}

export function FormResidue(props: FormResidueProps): ReactElement {
  const context = useContext(FormRow);
  return <div {...controlElement(props, 'residue', context)} data-rfm-residue={props.item} data-rfm-code={props.code} />;
}
