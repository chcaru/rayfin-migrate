import { str } from './code.js';
import type { AppParameter, MeasureValuesSpec, QueryModule, ScaleModule, TemplateSegment } from './input.js';

/** The filter input and drawing titles of a query's wired Measure Names domain. */
export interface MeasureNamesBinding {
  readonly field: string;
  readonly filter: string;
  readonly members: readonly { readonly id: string; readonly title: string }[];
}

interface MemberSlot {
  readonly input: string;
  readonly members: readonly string[];
}

function memberSlots(segments: readonly TemplateSegment[]): MemberSlot[] {
  return segments.flatMap((s) => {
    if (s.kind === 'slot' && s.form.kind === 'memberCondition') return [{ input: s.input, members: s.form.members }];
    return s.kind === 'optional' ? memberSlots(s.segments) : [];
  });
}

/** Relates the ids the query keeps to the widened chart's titles, never to the control's labels. */
export function measureNamesBinding(
  query: QueryModule,
  measureValues: MeasureValuesSpec | undefined,
  inputs: readonly AppParameter[],
): MeasureNamesBinding | undefined {
  if (measureValues?.values === undefined) return undefined;
  const slots = query.module?.variants.flatMap((v) => v.status === 'served' ? memberSlots(v.template.segments) : []) ?? [];
  const slot = slots[0];
  if (slot === undefined) return undefined;
  if (slots.some((s) => s.input !== slot.input || s.members.length !== slot.members.length || s.members.some((id, i) => id !== slot.members[i]))) {
    throw new Error(`query ${query.name}: the Measure Names domain differs between slots`);
  }
  const filter = inputs.find((p) => p.input.id === slot.input && p.input.kind === 'filter' && p.input.shape === 'members');
  if (filter === undefined || !query.module?.inputs.some((use) => use.input === slot.input)) {
    throw new Error(`query ${query.name}: no Measure Names filter input ${slot.input}`);
  }
  const titles = new Map(measureValues.members.map((m) => [m.key, m.title]));
  const members = slot.members.map((id) => {
    const title = titles.get(id);
    if (title === undefined) throw new Error(`query ${query.name}: no drawing title for Measure Names member ${id}`);
    return { id, title };
  });
  return { field: measureValues.names, filter: filter.key, members };
}

/** The binding for an explicit categorical Measure Names legend, if the chart has one. */
export function measureNamesLegend(scale: ScaleModule, bindings: ReadonlyMap<string, MeasureNamesBinding>): MeasureNamesBinding | undefined {
  const binding = bindings.get(scale.sheet);
  return scale.field === binding?.field && scale.ramp === undefined && scale.combination === undefined && (scale.members?.length ?? 0) > 0
    ? binding
    : undefined;
}

/** The chart's domain as code, pairing the ids the filter writes with titles the drawing uses. */
export function measureNamesMembers(binding: MeasureNamesBinding): string {
  return `[${binding.members.map(({ id, title }) => `{ id: ${str(id)}, title: ${str(title)} }`).join(', ')}]`;
}

/** The runtime hook shared by an app's wired charts and legends. */
export const MEASURE_NAMES_HOOK = `import { measureNamesState, useInput, type Filter } from '@rayfin-migrate/kit';

/** Follow the same selection as the query, translated to the chart's Measure Names titles. */
export function useKeptMeasureNames(filter: Filter<'members'>, members: readonly { readonly id: string; readonly title: string }[]): readonly string[] {
  const [predicate] = useInput(filter);
  const state = measureNamesState(predicate, members.map((m) => m.id));
  if (state.kind !== 'in') return state.kind === 'all' ? members.map((m) => m.title) : [];
  const ids = new Set(state.values.map((v) => v.value));
  return members.filter((m) => ids.has(m.id)).map((m) => m.title);
}
`;
