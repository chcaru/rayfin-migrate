import {
  useContext, useEffect, useLayoutEffect, useMemo, useRef,
  type CSSProperties, type ReactElement, type ReactNode,
} from 'react';
import type { FieldValue } from '../records.js';
import { FormRow, twips, type FormRowContext } from './controls.js';
import type { DefinedList } from './lists.js';
import { FormProbeSizes, registerFormProbe } from './probe.js';
import type { FormStore, FormView, FormWindow, RecordMove } from './store.js';

export interface FormSectionProps {
  readonly kind: 'header' | 'detail' | 'footer';
  readonly height: number;
  readonly background?: string;
  readonly alternateBackground?: string;
  readonly canGrow?: boolean;
  readonly visible?: boolean;
  readonly children?: ReactNode;
}

export function FormSection(props: FormSectionProps): ReactElement {
  const { kind, height, background, alternateBackground, canGrow, visible = true } = props;
  return (
    <FormRow.Consumer>
      {({ position }) => (
        <section
          data-rfm-form-section={kind}
          data-rfm-record={position || undefined}
          data-rfm-can-grow={canGrow === true}
          hidden={!visible}
          style={{
            boxSizing: 'border-box', position: 'relative', width: '100%', height: twips(height),
            backgroundColor: position > 0 && position % 2 === 0 ? alternateBackground ?? background : background,
          }}
        >
          {props.children}
        </section>
      )}
    </FormRow.Consumer>
  );
}

export interface FormPageProps {
  readonly store: FormStore;
  readonly width: number;
  readonly view?: FormView;
  readonly window?: FormWindow;
  readonly insideWidth?: number;
  readonly insideHeight?: number;
  readonly headerHeight?: number;
  readonly detailHeight: number;
  readonly footerHeight?: number;
  readonly header?: ReactNode;
  readonly detail?: ReactNode;
  readonly footer?: ReactNode;
  readonly datasheet?: ReactNode;
  readonly navigationButtons?: boolean;
  readonly recordSelectors?: boolean;
  readonly caption?: string;
}

function showResult(pending: Promise<unknown>): void {
  void pending.catch(() => { /* the store reports read errors */ });
}

function Navigation({ store }: { readonly store: FormStore }): ReactElement {
  const { position, count, countUnavailable, status } = store.state;
  const moves: readonly [RecordMove, string, string, boolean][] = [
    ['first', 'First record', '⏮', position <= 1],
    ['previous', 'Previous record', '◀', position <= 1],
    ['next', 'Next record', '▶', position >= count],
    ['last', 'Last record', '⏭', countUnavailable !== undefined || position >= count],
  ];
  return (
    <nav aria-label="Records" style={{ display: 'flex', alignItems: 'center', gap: 4 }}>
      {moves.map(([move, label, glyph, disabled]) => (
        <button key={move} type="button" aria-label={label}
          disabled={status !== 'ready' || disabled} onClick={() => showResult(store.goTo(move))}>
          {glyph}
        </button>
      ))}
      <output>{countUnavailable === undefined ? `${position} of ${count}` : position}</output>
    </nav>
  );
}

function Continuous({
  store, rowHeight, height, context, recordSelectors, children,
}: {
  readonly store: FormStore;
  readonly rowHeight: number;
  readonly height: number;
  readonly context: FormRowContext;
  readonly recordSelectors?: boolean | undefined;
  readonly children?: ReactNode;
}): ReactElement {
  const scroller = useRef<HTMLDivElement>(null);
  const { count, first, rows, position, revision } = store.state;
  const { show, goTo } = store;
  const capacity = Math.max(1, Math.ceil(height / rowHeight));
  function windowAt(top: number): readonly [number, number] {
    const first = Math.floor(top / rowHeight);
    return [first, Math.max(1, Math.ceil((height + top) / rowHeight) - first)];
  }
  useEffect(() => {
    const top = scroller.current?.scrollTop ?? 0;
    const first = Math.floor(top / rowHeight);
    showResult(show(first, Math.max(1, Math.ceil((height + top) / rowHeight) - first)));
  }, [show, rowHeight, height, revision]);
  useLayoutEffect(() => {
    const element = scroller.current;
    if (!element || position < 1) return;
    const top = (position - 1) * rowHeight;
    if (top < element.scrollTop || top + rowHeight > element.scrollTop + height) {
      element.scrollTop = Math.min(top, Math.max(0, count * rowHeight - height));
      const first = Math.floor(element.scrollTop / rowHeight);
      showResult(show(first, Math.max(1, Math.ceil((height + element.scrollTop) / rowHeight) - first)));
    }
  }, [position, rowHeight, height, count, show]);
  return (
    <div ref={scroller} data-rfm-form-scroll="" style={{ position: 'relative', overflowY: 'auto', height, paddingInlineStart: recordSelectors ? 14 : 0 }}
      onScroll={(event) => { showResult(show(...windowAt(event.currentTarget.scrollTop))); }}>
      <div style={{ position: 'relative', height: count * rowHeight }}>
        {rows.slice(0, capacity + 1).map((row, i) => {
          const record = first + i + 1;
          return (
            <div key={record} data-rfm-form-record={record} data-rfm-current={record === position}
              style={{ position: 'absolute', top: (record - 1) * rowHeight, width: '100%', height: rowHeight }}
              onFocus={() => { if (record !== position) showResult(goTo(record)); }}>
              {recordSelectors && <RecordSelector active={record === position} />}
              <FormRow.Provider value={{ ...context, row, position: record }}>{children}</FormRow.Provider>
            </div>
          );
        })}
      </div>
    </div>
  );
}

function RecordSelector({ active }: { readonly active: boolean }): ReactElement {
  return (
    <span data-rfm-record-selector="" aria-hidden="true" style={{
      position: 'absolute', insetInlineStart: -14, width: 14, insetBlock: 0,
      backgroundColor: 'ButtonFace', color: 'ButtonText', fontSize: 10, textAlign: 'center',
    }}>{active ? '▶' : ''}</span>
  );
}

export function FormPage(props: FormPageProps): ReactElement {
  const { store, width, headerHeight = 0, footerHeight = 0 } = props;
  const { definition, state, permissions, open } = store;
  const view = props.view ?? definition.view;
  const window = props.window ?? open.window ?? definition.window;
  const override = useContext(FormProbeSizes)?.[definition.id];
  const frameWidth = override?.width ?? props.insideWidth ?? width;
  const insideHeight = override?.height ?? props.insideHeight;
  const opening = useRef({ width: frameWidth, height: insideHeight }).current;
  const article = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    const element = article.current;
    return element ? registerFormProbe({ element, store, view, window }) : undefined;
  }, [store, view, window]);
  const heightDelta = view === 'single' && insideHeight !== undefined && opening.height !== undefined
    ? insideHeight - opening.height : 0;
  const lists = useMemo(() => new Map<DefinedList, Promise<readonly (readonly FieldValue[])[]>>(), [definition, open, state.revision]);
  const context: FormRowContext = {
    row: state.current, position: 0, widthDelta: frameWidth - opening.width,
    heightDelta, revision: state.revision, lists,
  };
  const rowHeight = Math.max(1, twips(props.detailHeight));
  const bodyHeight = insideHeight === undefined
    ? rowHeight * Math.max(1, Math.min(10, state.count))
    : Math.max(1, twips(insideHeight - headerHeight - footerHeight));
  const css: CSSProperties = { width: twips(frameWidth), position: 'relative' };
  if (override?.height !== undefined) css.height = twips(override.height);
  else if (insideHeight !== undefined) css.minHeight = twips(insideHeight);
  return (
    <article
      data-rfm-form={definition.id}
      data-rfm-view={view}
      data-rfm-window={window}
      data-rfm-status={state.status}
      data-rfm-position={state.position}
      data-rfm-count={state.countUnavailable === undefined ? state.count : undefined}
      data-rfm-count-unavailable={state.countUnavailable}
      data-rfm-pages-read={state.reads}
      data-rfm-key={JSON.stringify(state.key)}
      data-rfm-permissions={JSON.stringify(permissions)}
      data-rfm-updatable={definition.source?.updatable ?? false}
      data-rfm-record-selectors={props.recordSelectors === true}
      ref={article}
      aria-label={props.caption}
      aria-busy={state.status === 'loading'}
      style={css}
    >
      {state.error && <output role="alert">{state.error.message}</output>}
      <FormRow.Provider value={context}>
        {view === 'datasheet' ? props.datasheet : (
          <>
            {props.header}
            {view === 'continuous'
              ? <Continuous store={store} rowHeight={rowHeight} height={bodyHeight} context={context} recordSelectors={props.recordSelectors}>{props.detail}</Continuous>
              : <div style={{ position: 'relative', marginInlineStart: props.recordSelectors ? 14 : 0 }}>
                  {props.recordSelectors && <RecordSelector active={state.position > 0} />}
                  {props.detail}
                </div>}
            {props.footer}
          </>
        )}
      </FormRow.Provider>
      {props.navigationButtons && <Navigation store={store} />}
    </article>
  );
}
