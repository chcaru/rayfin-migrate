import { act, createElement, useLayoutEffect } from 'react';
import { createRoot } from 'react-dom/client';
import { useSelectOn, type SelectionSource } from '../src/state/selection.js';

type SelectHandler = ReturnType<typeof useSelectOn>['onSelect'];

export function selectionHandler(source: SelectionSource): SelectHandler {
  const result: { onSelect?: SelectHandler } = {};
  function Binding() {
    const { onSelect } = useSelectOn(source);
    useLayoutEffect(() => { result.onSelect = onSelect; }, [onSelect]);
    return null;
  }
  const wasAct = globalThis.IS_REACT_ACT_ENVIRONMENT;
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  const root = createRoot(document.createElement('div'));
  try {
    act(() => root.render(createElement(Binding)));
  } finally {
    act(() => root.unmount());
    globalThis.IS_REACT_ACT_ENVIRONMENT = wasAct;
  }
  if (result.onSelect === undefined) throw new Error('selection source did not mount');
  return result.onSelect;
}
