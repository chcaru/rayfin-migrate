import { useContext, useEffect, useLayoutEffect, useMemo, useRef, type CSSProperties, type ReactElement } from 'react';
import type { Formatter } from '../format.js';
import type { FieldValue, RecordRow } from '../records.js';
import { ScrollFrame, useScrollWindow } from '../scrollWindow.js';
import { FormRow, shownValue, twips, useList } from './controls.js';
import type { DefinedList } from './lists.js';
import { formProbeCell, FormProbeSizes } from './probe.js';
import { richTextPlain, unavailableRichText, unsupportedRichText } from './richText.js';
import type { FormReaders, FormStore } from './store.js';

export interface FormDatasheetColumn {
  readonly id: string;
  readonly field?: string;
  readonly caption?: string;
  readonly order?: number;
  readonly tabIndex?: number;
  readonly tabStop?: boolean;
  readonly width?: number;
  readonly defaultWidth?: number;
  readonly hidden?: boolean;
  readonly enabled?: boolean;
  readonly locked?: boolean;
  readonly kind?: 'textBox' | 'comboBox';
  readonly format?: Formatter;
  readonly richText?: boolean;
  readonly decimals?: number;
  readonly list?: DefinedList;
  readonly style?: CSSProperties;
  readonly value?: (row: RecordRow) => FieldValue;
  readonly onClick?: (row: RecordRow) => void;
}

export interface FormDatasheetProps {
  readonly store: FormStore;
  readonly columns: readonly FormDatasheetColumn[];
  readonly readers?: FormReaders;
  readonly width: number;
  readonly height: number;
  readonly rowHeight?: number;
  readonly headerHeight?: number;
  readonly recordSelectors?: boolean;
  readonly style?: CSSProperties;
}

function columnWidth(column: FormDatasheetColumn): number {
  const width = column.width;
  return twips(width !== undefined && width >= 0 ? width : (column.defaultWidth ?? 1440));
}

function visibleColumns(columns: readonly FormDatasheetColumn[]): FormDatasheetColumn[] {
  const lastAtIndex = new Map<string, FormDatasheetColumn>();
  const index = (column: FormDatasheetColumn) => `${column.order ?? ''}:${column.tabIndex}`;
  for (const column of columns) {
    if (column.tabIndex !== undefined) lastAtIndex.set(index(column), column);
  }
  const last = (column: FormDatasheetColumn) => Number(lastAtIndex.get(index(column)) === column);
  // Keep source order after the last declaration in each tied group.
  return columns.filter((column) => !column.hidden).sort((a, b) =>
    (a.order ?? Number.MAX_SAFE_INTEGER) - (b.order ?? Number.MAX_SAFE_INTEGER)
    || (a.tabIndex ?? Number.MAX_SAFE_INTEGER) - (b.tabIndex ?? Number.MAX_SAFE_INTEGER)
    || last(b) - last(a));
}

function cellValue(row: RecordRow, column: FormDatasheetColumn): FieldValue {
  if (column.value) return column.value(row);
  if (column.field === undefined) return null;
  const value = Object.hasOwn(row, column.field) ? row[column.field] : undefined;
  if (value === undefined) throw new Error(`Datasheet record is missing field ${JSON.stringify(column.field)}`);
  return value;
}

function run(read: Promise<unknown>): void {
  void read.catch(() => { /* the store reports read errors */ });
}

function Cell({ column, row, record, focus, readers }: {
  readonly column: FormDatasheetColumn;
  readonly row: RecordRow;
  readonly record: number;
  readonly focus: () => void;
  readonly readers?: FormReaders | undefined;
}): ReactElement {
  const value = cellValue(row, column);
  const click = column.enabled === false ? undefined : column.onClick;
  const rich = !column.list && column.richText === true && (column.field !== undefined || column.value !== undefined);
  const cell = {
    id: `${column.id}-${record}`,
    'data-rfm-control': column.id,
    'data-rfm-control-kind': column.kind ?? 'textBox',
    'data-rfm-record': record,
    'data-rfm-field': column.field,
    'data-rfm-value': rich ? undefined : shownValue(value),
    'data-rfm-visible': true,
    'data-rfm-enabled': column.enabled !== false,
    'data-rfm-locked': column.locked === true,
    'data-rfm-tab-stop': column.tabStop,
    'data-rfm-decimals': column.decimals,
    'data-rfm-readonly': true,
    'aria-disabled': column.enabled === false || undefined,
    tabIndex: column.enabled === false ? undefined : column.tabStop === false ? -1 : 0,
    style: { ...column.style, padding: 0, overflow: 'hidden', whiteSpace: 'nowrap', textOverflow: 'ellipsis' } satisfies CSSProperties,
    onFocus: focus,
    onClick: () => { focus(); click?.(row); },
    onKeyDown: click ? (event: React.KeyboardEvent) => {
      if (event.key === 'Enter') click(row);
    } : undefined,
  };
  if (rich) {
    const text = richTextPlain(value);
    const failed = text === null;
    return <td {...cell} data-rfm-rich-text="true" data-rfm-value-status={failed ? unsupportedRichText : undefined}
      aria-invalid={failed || undefined} style={{ ...cell.style, whiteSpace: 'pre-wrap' }}>
      {failed ? <span role="alert">{unavailableRichText}</span> : text}
    </td>;
  }
  if (!column.list) return <td {...cell}>{column.format?.format(value) ?? shownValue(value)}</td>;
  if (!readers) throw new Error(`Datasheet list ${JSON.stringify(column.list.definition.id)} needs readers`);
  return <ListCell cell={cell} list={column.list} value={value} readers={readers} />;
}

function ListCell({ cell, list, value, readers }: {
  readonly cell: React.ComponentProps<'td'> & { readonly id: string };
  readonly list: DefinedList;
  readonly value: FieldValue;
  readonly readers: FormReaders;
}): ReactElement {
  const { rows, loading, error } = useList(list, readers, useContext(FormRow));
  const { id, boundColumn, columns, limitToList = false, source } = list.definition;
  return (
    <td {...cell} data-rfm-list={id} data-rfm-bound-column={boundColumn} data-rfm-list-error={error}
      data-rfm-column-count={columns} data-rfm-limit-to-list={limitToList}
      data-rfm-list-loading={loading} data-rfm-list-entity={source.kind === 'entity' ? source.entity.id : undefined}>
      {list.shown(rows, value)}
      <datalist data-rfm-list-for={cell.id}>
        {rows.map((row, i) => <option key={i} data-rfm-values={JSON.stringify(row.map(formProbeCell))} />)}
      </datalist>
    </td>
  );
}

export function FormDatasheet({
  store, columns, readers, width, height, rowHeight = 300, headerHeight = 300, recordSelectors = false, style,
}: FormDatasheetProps): ReactElement {
  const visible = useMemo(() => visibleColumns(columns), [columns]);
  const rowSize = Math.max(1, twips(rowHeight));
  const headerSize = Math.max(1, twips(headerHeight));
  const override = useContext(FormProbeSizes)?.[store.definition.id];
  const viewportWidth = twips(override?.width ?? width);
  const viewportHeight = twips(override?.height ?? height);
  const viewport = useScrollWindow(viewportHeight, rowSize, store.state.count, headerSize);
  const { first, shown, scrollTo } = viewport;
  const { show, goTo } = store;
  const { position, count, countUnavailable, revision } = store.state;
  const visibleWindow = useRef({ first, shown });
  useLayoutEffect(() => { visibleWindow.current = { first, shown }; }, [first, shown]);
  useEffect(() => { run(show(first, shown)); }, [show, first, shown, revision]);
  useLayoutEffect(() => {
    if (position <= 0) return;
    const { first: from, shown: size } = visibleWindow.current;
    const record = position - 1;
    if (record < from || record >= from + size) scrollTo(record);
  }, [position, revision, scrollTo]);
  const selectorWidth = recordSelectors ? 14 : 0;
  const widths = visible.map(columnWidth);
  const tableWidth = selectorWidth + widths.reduce((total, value) => total + value, 0);
  const sheet = (
    <table
      aria-rowcount={countUnavailable === undefined ? count + 1 : -1}
      data-rfm-datasheet={store.definition.id} aria-readonly="true"
      style={{ ...style, width: tableWidth, tableLayout: 'fixed', borderCollapse: 'separate', borderSpacing: 0 }}
    >
      <colgroup>
        {recordSelectors && <col style={{ width: selectorWidth }} />}
        {visible.map((column, i) => <col key={column.id} style={{ width: widths[i] }} />)}
      </colgroup>
      <thead>
        <tr style={{ height: headerSize }}>
          {recordSelectors && <th scope="col" aria-label="Record selector" />}
          {visible.map((column) => (
            <th key={column.id} scope="col" data-rfm-datasheet-column={column.id}>
              {column.caption ?? column.field ?? column.id}
            </th>
          ))}
        </tr>
      </thead>
      <tbody>
        {store.state.rows.map((row, index) => {
          const record = store.state.first + index + 1;
          if (record <= first || record > first + shown) return null;
          return (
            <tr key={record} aria-rowindex={record + 1} data-rfm-form-record={record} data-rfm-current={record === position} style={{ height: rowSize }}>
              {recordSelectors && <th scope="row" data-rfm-record-selector="">{record === position ? '▶' : ''}</th>}
              {visible.map((column) => (
                <Cell key={column.id} column={column} row={row} record={record} readers={readers}
                  focus={() => { if (column.enabled !== false && position !== record) run(goTo(record)); }} />
              ))}
            </tr>
          );
        })}
      </tbody>
    </table>
  );
  return viewport.scrolls || tableWidth > viewportWidth
    ? <ScrollFrame id={store.definition.id} width={viewportWidth} height={viewportHeight} window={viewport} horizontal>{sheet}</ScrollFrame>
    : sheet;
}
