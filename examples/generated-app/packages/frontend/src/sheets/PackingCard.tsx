import { defaultTooltip, text, textStyle, useQuery, ValueCard } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { packingCard } from '../queries/packing-card';
import { SheetStatus } from './SheetStatus';

const { sales, profit } = packingCard.fields;

/** Text styles of the labels and tooltips, as the workbook sets them. */
const normalIn287758 = textStyle({ bold: false, color: '#287758' });
const text18ptInA6304F = textStyle({ fontSize: 18, color: '#a6304f' });

/** Worksheet 'Packing Card'. A text sheet with no rows or columns, shown as a value card. */
export function PackingCard(): ReactElement {
  const state = useQuery(packingCard);
  if (state.status !== 'success') return <SheetStatus state={state} />;
  return (
    <ValueCard
      id="packing-card"
      data={state.rows}
      label={[sales.continuous, profit.continuous]}
      labelText={text`${normalIn287758}${sales}${text18ptInA6304F}\n${profit}`}
      labelStyle={{ fontFamily: 'Verdana', fontSize: 11, fontWeight: 'bold' }}
      tooltipText={defaultTooltip(profit, sales)}
    />
  );
}
