import {
  createContext, useContext, useEffect, useLayoutEffect, useMemo, useState, useSyncExternalStore,
  type ComponentType, type ReactElement,
} from 'react';
import { ExactNumber, type FieldValue, type FilterTerm, type RecordRow } from '@rayfin-migrate/kit';
import {
  FormWindows, useFormStore,
  type FormDef, type FormOpen, type FormReaders, type FormStore, type FormWindowActions, type RecordMove,
} from '@rayfin-migrate/kit/forms';
import { field } from './form-values';

export interface FormProps {
  readonly route: readonly string[];
  readonly open: FormOpen;
  readonly windows: FormWindowActions;
  readonly insideWidth?: number;
  readonly insideHeight?: number;
}

type Controls = Readonly<Record<string, (row: RecordRow | null) => FieldValue>>;

interface Mounted {
  readonly route: readonly string[];
  readonly store: FormStore;
  readonly controls: Controls;
  readonly filterReady: boolean;
}

interface App {
  readonly readers: FormReaders;
  readonly views: Readonly<Record<string, ComponentType<FormProps>>>;
  readonly mounted: ReadonlyMap<string, Mounted>;
  update(route: string, form: Mounted | undefined): void;
  subscribe(this: void, listener: () => void): () => void;
}

const Runtime = createContext<App | null>(null);
type Ref =
  | { readonly kind: 'field'; readonly form: string; readonly field: string }
  | { readonly kind: 'control'; readonly form: string; readonly control: string; readonly through?: { readonly host: string; readonly control: string } };
type Filter = readonly { readonly field: string; readonly equals: Ref }[];
interface ObjectRef { readonly objectType: 'form' | 'report'; readonly name: string }
type NavStep =
  | { readonly kind: 'openForm'; readonly form: string; readonly at?: { readonly key: string; readonly from: Ref };
      readonly dataMode: 'propertySettings' | 'edit' | 'readOnly' | 'add'; readonly window: 'normal' | 'dialog' }
  | { readonly kind: 'openReport'; readonly report: string }
  | { readonly kind: 'close'; readonly object?: ObjectRef }
  | { readonly kind: 'goToRecord'; readonly object?: ObjectRef; readonly to:
      | { readonly kind: 'first' | 'last' | 'new' }
      | { readonly kind: 'previous' | 'next'; readonly by: number }
      | { readonly kind: 'goTo'; readonly record: number } };

function getView(app: App, id: string): ComponentType<FormProps> {
  const View = Object.hasOwn(app.views, id) ? app.views[id] : undefined;
  if (!View) throw new Error(`Form ${JSON.stringify(id)} has no view`);
  return View;
}

function findForm(app: App, id: string, via?: Ref & { readonly kind: 'control' }): Mounted | undefined {
  return [...app.mounted.values()].findLast(({ store, route }) => store.definition.id === id
    && (!via?.through || (route.at(-1) === via.through.control && route.at(-2) === via.through.host)));
}

function mounted(app: App, id: string, via?: Ref & { readonly kind: 'control' }): Mounted {
  const match = findForm(app, id, via);
  if (!match) throw new Error(`Form ${JSON.stringify(id)} is not open`);
  return match;
}

function sourceValue(instance: Mounted, ref: Ref, record: RecordRow | null): FieldValue {
  if (ref.kind === 'field') return field(record, ref.field);
  const control = Object.hasOwn(instance.controls, ref.control) ? instance.controls[ref.control] : undefined;
  if (!control) throw new Error(`Form ${JSON.stringify(ref.form)} has no value for control ${JSON.stringify(ref.control)}`);
  return control(record);
}

function resolve(app: App, ref: Ref, current: Mounted, row?: RecordRow): FieldValue {
  const via = ref.kind === 'control' ? ref : undefined;
  const same = ref.form === current.store.definition.id && !via?.through;
  const instance = same ? current : mounted(app, ref.form, via);
  return sourceValue(instance, ref, (same ? row : undefined) ?? instance.store.state.current);
}

type ReadFilter =
  | { readonly status: 'ready'; readonly terms: readonly FilterTerm[] }
  | { readonly status: 'waiting' | 'error'; readonly message: string };

const EMPTY_FILTER: ReadFilter = { status: 'ready', terms: [] };
const noSubscription = (): (() => void) => () => {};

function equalFilterValue(a: FieldValue, b: FieldValue): boolean {
  if (a instanceof Date && b instanceof Date) return a.getTime() === b.getTime();
  if (a instanceof ExactNumber && b instanceof ExactNumber) return a.scale === b.scale && a.decimal === b.decimal;
  return Object.is(a, b);
}

function filterSnapshot(app: App, filter: Filter, route: string): () => ReadFilter {
  let last: ReadFilter = EMPTY_FILTER;
  function publish(next: ReadFilter): ReadFilter {
    if (next.status === 'ready' && last.status === 'ready') {
      const terms = last.terms;
      if (next.terms.length === terms.length && next.terms.every(({ field: name, equals }, i) => {
        const old = terms[i];
        return old !== undefined && old.field === name && equalFilterValue(old.equals, equals);
      })) return last;
    } else if (next.status !== 'ready' && last.status === next.status && last.message === next.message) {
      return last;
    }
    last = next;
    return next;
  }
  return () => {
    const terms: FilterTerm[] = [];
    for (const { field: name, equals } of filter) {
      const source = findForm(app, equals.form, equals.kind === 'control' ? equals : undefined);
      const id = JSON.stringify(equals.form);
      if (!Object.hasOwn(app.views, equals.form) || (source && JSON.stringify(source.route) === route)) {
        return publish({ status: 'error', message: `Cannot read query filter from form ${id}` });
      }
      if (source?.store.state.status === 'error') {
        return publish({ status: 'error', message: `Cannot read query filter from form ${id}` });
      }
      if (!source?.filterReady || source.store.state.status !== 'ready') {
        return publish({ status: 'waiting', message: `Waiting for query filter from form ${id}` });
      }
      try {
        terms.push({ field: name, equals: sourceValue(source, equals, source.store.state.current) });
      } catch {
        return publish({ status: 'error', message: `Cannot read query filter from form ${id}` });
      }
    }
    return publish({ status: 'ready', terms });
  };
}

async function navigate(app: App, props: FormProps, current: Mounted, steps: readonly NavStep[], row?: RecordRow): Promise<string> {
  for (const step of steps) {
    switch (step.kind) {
      case 'openForm': {
        const result = props.windows.open(step.form, {
          dataMode: step.dataMode,
          window: step.window === 'dialog' ? 'dialog' : 'page',
          ...(step.at ? { at: [{ field: step.at.key, equals: resolve(app, step.at.from, current, row) }] } : {}),
        });
        if (result.result === 'notSupported') return 'Opening a form to add a record is not supported in this app.';
        if (result.dismissed) await result.dismissed;
        break;
      }
      case 'openReport':
        return 'Opening a report is not supported in this app.';
      case 'close':
        if (step.object?.objectType === 'report') return 'Closing a report is not supported in this app.';
        props.windows.close(step.object?.name);
        break;
      case 'goToRecord': {
        if (step.object?.objectType === 'report') return 'Moving to a record in a report is not supported in this app.';
        const target = step.object ? mounted(app, step.object.name).store : current.store;
        const to = step.to;
        const move: RecordMove = to.kind === 'goTo' ? to.record
          : to.kind === 'next' ? Math.max(1, target.state.position + to.by)
            : to.kind === 'previous' ? Math.max(1, target.state.position - to.by)
              : to.kind;
        if (await target.goTo(move) === 'notSupported') {
          if (move === 'new') return 'Adding a record is not supported in this app.';
          if (move === 'last') return 'Moving to the last record is not available because the record count is unknown.';
          return 'Moving to this record is not supported in this app.';
        }
        break;
      }
    }
  }
  return '';
}

export function useDisplayedForm(definition: FormDef, props: FormProps, controls: Controls, terms: Filter) {
  const app = useContext(Runtime);
  if (!app) throw new Error('Form rendered without its app');
  const route = JSON.stringify(props.route);
  const filtered = terms.length > 0 && !props.open.noRecords;
  const snapshot = useMemo(() => filtered ? filterSnapshot(app, terms, route) : () => EMPTY_FILTER, [app, filtered, route, terms]);
  const filter = useSyncExternalStore(filtered ? app.subscribe : noSubscription, snapshot, snapshot);
  const open = useMemo<FormOpen>(() => {
    if (filter.status !== 'ready') return { ...props.open, noRecords: true };
    if (filter.terms.length === 0) return props.open;
    return { ...props.open, filter: [...props.open.filter ?? [], ...filter.terms] };
  }, [props.open, filter]);
  const store = useFormStore(definition, app.readers, open);
  const current = { route: props.route, store, controls, filterReady: filter.status === 'ready' };
  const [message, setMessage] = useState('');
  useLayoutEffect(() => () => { app.update(route, undefined); }, [app, route]);
  useLayoutEffect(() => { app.update(route, current); });
  return {
    store,
    readers: app.readers,
    message,
    filterStatus: filter.status,
    filterMessage: filter.status === 'ready' ? undefined : filter.message,
    subform(id: string, name: string, child: FormOpen, width: number, height: number): ReactElement {
      const View = getView(app, id);
      return <View route={[...props.route, definition.id, name]} open={child} windows={props.windows} insideWidth={width} insideHeight={height} />;
    },
    navigate(steps: readonly NavStep[], row?: RecordRow): void {
      void navigate(app, props, current, steps, row).then(setMessage, (error: unknown) => {
        setMessage(error instanceof Error ? error.message : 'Form navigation failed');
      });
    },
  };
}

interface FormTotals {
  readonly values: readonly FieldValue[];
  readonly loading: boolean;
  readonly error?: string;
}

export function useFormTotals(
  store: FormStore,
  requests: readonly { readonly fn: 'sum' | 'count'; readonly field?: string }[],
): FormTotals {
  const { aggregate, state: { revision, status }, open: { noRecords } } = store;
  const request = useMemo(() => ({ aggregate, revision, requests }), [aggregate, revision, requests]);
  const [totals, setTotals] = useState<{ request: typeof request; values: readonly FieldValue[]; error?: string } | null>(null);
  useEffect(() => {
    if (status !== 'ready' || noRecords || request.requests.length === 0) return;
    let live = true;
    void Promise.all(request.requests.map(({ fn, field: name }) => request.aggregate(fn, name))).then(
      (values) => { if (live) setTotals({ request, values }); },
      (error: unknown) => { if (live) setTotals({ request, values: [], error: error instanceof Error ? error.message : 'Form total failed' }); },
    );
    return () => { live = false; };
  }, [request, status, noRecords]);
  if (totals?.request === request) return {
    values: totals.values, loading: false, ...(totals.error === undefined ? {} : { error: totals.error }),
  };
  return { values: [], loading: !noRecords && status !== 'error' && requests.length > 0 };
}

export function FormApp({
  definitions, views, readers, initial,
}: {
  readonly definitions: readonly FormDef[];
  readonly views: App['views'];
  readonly readers: FormReaders;
  readonly initial: string;
}): ReactElement {
  const app = useMemo<App>(() => {
    const mounted = new Map<string, Mounted>();
    const listeners = new Set<() => void>();
    return {
      views, readers, mounted,
      update(route, form) {
        if (form) mounted.set(route, form);
        else mounted.delete(route);
        for (const listen of listeners) listen();
      },
      subscribe(listen) {
        listeners.add(listen);
        return () => { listeners.delete(listen); };
      },
    };
  }, [views, readers]);
  return (
    <Runtime.Provider value={app}>
      <FormWindows forms={definitions} initial={initial}>
        {({ form, instance, open }, windows) => {
          const View = getView(app, form.id);
          return <View route={[String(instance)]} open={open} windows={windows} />;
        }}
      </FormWindows>
    </Runtime.Provider>
  );
}
