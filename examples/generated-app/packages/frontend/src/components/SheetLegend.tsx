import {
  ColorLegend,
  ShapeLegend,
  SizeLegend,
  useQuery,
  type ColorScale,
  type Field,
  type FieldUse,
  type MarkType,
  type QueryDefinition,
  type Row,
} from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

export interface SheetLegendProps<R extends Row> {
  readonly id: string;
  /** The query of the sheet whose colors the legend shows. */
  readonly query: QueryDefinition<void, R>;
  readonly scale: ColorScale;
  /** The measures of the layers the scale colors: rows where all are null draw no mark and list no member. */
  readonly measures?: readonly Field[];
}

/** A color legend zone: the sheet's scale, with the members of the marks the sheet's rows draw. */
export function SheetLegend<R extends Row>({ id, query, scale, measures }: SheetLegendProps<R>): ReactElement {
  const state = useQuery(query);
  return (
    <ColorLegend id={id} scale={scale} data={state.status === 'success' ? state.rows : undefined} measures={measures} />
  );
}

export interface SheetSizeLegendProps<R extends Row> {
  readonly id: string;
  /** The query of the sheet whose marks the legend sizes. */
  readonly query: QueryDefinition<void, R>;
  /** The field the sheet sizes its marks by, on the library's default scale for the mark. */
  readonly field: FieldUse;
  readonly mark: MarkType;
  /** The measures of the layers it sizes: rows where all are null draw no mark and list no value. */
  readonly measures?: readonly Field[];
}

/** A size legend zone: the sizes the sheet's marks take over the values its rows draw. */
export function SheetSizeLegend<R extends Row>({
  id,
  query,
  field,
  mark,
  measures,
}: SheetSizeLegendProps<R>): ReactElement {
  const state = useQuery(query);
  return (
    <SizeLegend
      id={id}
      scale={field}
      mark={mark}
      data={state.status === 'success' ? state.rows : undefined}
      measures={measures}
    />
  );
}

export interface SheetShapeLegendProps<R extends Row> {
  readonly id: string;
  /** The query of the sheet whose marks the legend shapes. */
  readonly query: QueryDefinition<void, R>;
  /** The field the sheet shapes its marks by, in the library's default shapes. */
  readonly field: FieldUse;
  /** The measures of the layers it shapes: rows where all are null draw no mark and list no member. */
  readonly measures?: readonly Field[];
}

/** A shape legend zone: the shapes of the members the sheet's rows draw. */
export function SheetShapeLegend<R extends Row>({
  id,
  query,
  field,
  measures,
}: SheetShapeLegendProps<R>): ReactElement {
  const state = useQuery(query);
  return (
    <ShapeLegend id={id} scale={field} data={state.status === 'success' ? state.rows : undefined} measures={measures} />
  );
}
