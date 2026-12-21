import { useEffect, useLayoutEffect, useMemo, useSyncExternalStore, type ReactElement, type ReactNode } from 'react';
import { dashboardHref } from '../navigation.js';
import { FormProbeSizes, registerFormOpener, type ProbeFormOpenOptions } from './probe.js';
import type { FormDataMode, FormDef, FormOpen, FormWindow } from './store.js';

export interface FormWindowEntry {
  readonly instance: number;
  readonly form: FormDef;
  readonly mode: FormWindow;
  readonly open: FormOpen;
}

type WindowEntry = FormWindowEntry & { readonly sizes?: ProbeFormOpenOptions['sizes'] };

export type OpenFormWindow = Omit<FormOpen, 'dataMode'> & { readonly dataMode?: FormDataMode };
export type OpenFormResult = { readonly result: 'opened'; readonly dismissed?: Promise<void> } | { readonly result: 'notSupported' };

export interface FormWindowActions {
  open(form: string, open?: OpenFormWindow): OpenFormResult;
  close(form?: string): boolean;
}

const EMPTY: FormOpen = Object.freeze({});

export function createFormWindows(
  forms: readonly FormDef[],
  initial: string,
  initialOpen: FormOpen = EMPTY,
  onPage?: (id: string) => void,
) {
  const byId = new Map(forms.map((form) => [form.id, form]));
  const first = byId.get(initial);
  if (first === undefined) throw new RangeError(`Unknown initial form ${JSON.stringify(initial)}`);
  const listeners = new Set<() => void>();
  const dismiss = new Map<number, () => void>();
  let next = 1;
  let entries: readonly WindowEntry[] = [{ instance: 0, form: first, mode: initialOpen.window ?? first.window, open: initialOpen }];

  function publish(stack: readonly WindowEntry[]): void {
    entries = stack;
    for (const listener of listeners) listener();
  }

  function openWindow(id: string, { dataMode, ...rest }: OpenFormWindow = EMPTY, sizes?: ProbeFormOpenOptions['sizes']): OpenFormResult {
    const form = byId.get(id);
    if (form === undefined) throw new RangeError(`Unknown form ${JSON.stringify(id)}`);
    if (dataMode === 'add') return { result: 'notSupported' };
    const mode = rest.window ?? form.window;
    const open = { ...rest, window: mode, ...(dataMode === undefined ? {} : { dataMode }) };
    const instance = next++;
    const dismissed = mode === 'dialog' ? new Promise<void>((done) => dismiss.set(instance, done)) : undefined;
    publish([...entries, { instance, form, open, mode, sizes }]);
    if (mode === 'page') onPage?.(id);
    return { result: 'opened', ...(dismissed === undefined ? {} : { dismissed }) };
  }

  const actions: FormWindowActions = {
    open: (id, options) => openWindow(id, options),
    close(form) {
      const at = form === undefined ? entries.length - 1 : entries.findLastIndex((entry) => entry.form.id === form);
      const entry = entries[at];
      if (!entry) return false;
      publish(entries.filter((_, i) => i !== at));
      dismiss.get(entry.instance)?.();
      dismiss.delete(entry.instance);
      if (entry.mode === 'page') {
        const page = entries.findLast((candidate) => candidate.mode === 'page');
        if (page) onPage?.(page.form.id);
      }
      return true;
    },
  };
  return {
    actions,
    openWindow,
    snapshot: () => entries,
    subscribe(this: void, fn: () => void) {
      listeners.add(fn);
      return () => { listeners.delete(fn); };
    },
  };
}

function route(): string | undefined {
  if (typeof window === 'undefined') return undefined;
  try { return decodeURIComponent(window.location.hash.slice(1)); }
  catch { return undefined; }
}

function setRoute(id: string): void {
  const hash = dashboardHref(id);
  if (window.location.hash !== hash) window.location.hash = hash;
}

export interface FormWindowsProps {
  readonly forms: readonly FormDef[];
  readonly initial: string;
  readonly initialOpen?: FormOpen;
  readonly children: (entry: FormWindowEntry, actions: FormWindowActions) => ReactNode;
}

/** Render page, pop-up, and modal windows in opening order. */
export function FormWindows({ forms, initial, initialOpen = EMPTY, children }: FormWindowsProps): ReactElement {
  const stack = useMemo(() => {
    const hash = route();
    const page = forms.find(({ id }) => id === hash);
    const open = page ? { ...(page.id === initial ? initialOpen : EMPTY), window: 'page' as const } : initialOpen;
    return createFormWindows(forms, page?.id ?? initial, open, setRoute);
  }, [forms, initial, initialOpen]);
  const entries = useSyncExternalStore(stack.subscribe, stack.snapshot, stack.snapshot);
  useLayoutEffect(() => registerFormOpener((id, at, options) => {
    stack.openWindow(id, { at, ...(options.dataMode === undefined ? {} : { dataMode: options.dataMode }) }, options.sizes);
    const opened = stack.snapshot().at(-1);
    if (!opened) throw new Error('Form window did not open');
    return opened.instance;
  }), [stack]);
  useEffect(() => {
    function change(): void {
      const id = route();
      if (id && forms.some((form) => form.id === id)
        && stack.snapshot().findLast((entry) => entry.mode === 'page')?.form.id !== id) {
        stack.actions.open(id, { window: 'page' });
      }
    }
    window.addEventListener('hashchange', change);
    return () => window.removeEventListener('hashchange', change);
  }, [stack, forms]);
  const activePage = entries.findLastIndex((entry) => entry.mode === 'page');
  const blocking = entries.findLastIndex(({ mode }) => mode === 'dialog' || mode === 'modal');
  return (
    <div data-rfm-form-windows="">
      {entries.map((entry, i) => {
        const { form, mode } = entry;
        const page = mode === 'page';
        const modal = mode === 'dialog' || mode === 'modal';
        return (
          <FormProbeSizes.Provider value={entry.sizes} key={entry.instance}>
            <div
              data-rfm-window-instance={entry.instance} data-rfm-window-mode={mode}
              hidden={page && i !== activePage} inert={i < blocking}
              role={page ? undefined : 'dialog'} aria-modal={modal || undefined} aria-label={page ? undefined : form.id}
              style={page ? undefined : { position: 'fixed', inset: modal ? 0 : `${i * 16}px auto auto ${i * 16}px`, zIndex: i + 1, overflow: 'auto' }}
              onKeyDown={(event) => { if (!page && event.key === 'Escape') stack.actions.close(form.id); }}
            >
              {!page && <button type="button" aria-label={`Close ${form.id}`} onClick={() => { stack.actions.close(form.id); }}>×</button>}
              {children(entry, stack.actions)}
            </div>
          </FormProbeSizes.Provider>
        );
      })}
    </div>
  );
}
