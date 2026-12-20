import {
  Dashboard,
  NavigationButton,
  ParameterControl,
  ShowHideButton,
  TextBlock,
  useParameterLabel,
  Zone,
} from '@rayfin-migrate/kit';
import { useState, type ReactElement } from 'react';

import { SalesByBreakdown } from '../sheets/SalesByBreakdown';
import { SegmentSummary } from '../sheets/SegmentSummary';
import { parameters } from '../state/parameters';

import '../theme/fonts.css';

/** Dashboard 'Details': 600 × 400 px, zones at absolute positions as the workbook lays them out. */
export function Details(): ReactElement {
  const [notesShown, setNotesShown] = useState(false);
  const asOfLabel = useParameterLabel(parameters.asOf);
  return (
    <Dashboard id="details" width={600} height={400}>
      <Zone id="text-2" rect={[0, 0, 600, 400]} margin={8}>
        <TextBlock
          id="text-2"
          paragraphs={[
            { runs: [{ text: 'About these figures', bold: true, fontSize: 14, color: '#1f3a5f' }] },
            { runs: [{ text: 'As of ' }, { text: asOfLabel }] },
          ]}
        />
      </Zone>
      <Zone id="button-3" rect={[12, 344, 180, 40]}>
        <NavigationButton
          id="button-3"
          to="overview"
          caption="Back to the overview"
          style={{ bold: true, fontSize: 12, color: '#1f3a5f' }}
          tooltip="Open the overview"
        />
      </Zone>
      <Zone id="button-4" rect={[468, 8, 120, 40]}>
        <ShowHideButton
          id="button-4"
          shown={notesShown}
          onToggle={setNotesShown}
          whenShown={{ caption: 'Hide notes' }}
          whenHidden={{ caption: 'Show notes', tooltip: 'Show the notes' }}
        />
      </Zone>
      <Zone id="segment-summary" rect={[216, 200, 360, 136]}>
        <SegmentSummary />
      </Zone>
      <Zone id="sales-by-breakdown" rect={[12, 56, 192, 272]}>
        <SalesByBreakdown />
      </Zone>
      {notesShown && (
        <Zone id="text-6" rect={[120, 80, 360, 240]} background="#f4f6f8">
          <TextBlock id="text-6" paragraphs={[{ runs: [{ text: 'Every figure in this workbook is invented.' }] }]} />
        </Zone>
      )}
      <Zone id="parameter-9" rect={[216, 56, 180, 48]}>
        <ParameterControl id="parameter-9" input={parameters.breakdown} mode="dropdown" title="Show sales by" />
      </Zone>
      <Zone id="parameter-10" rect={[216, 112, 180, 32]}>
        <ParameterControl id="parameter-10" input={parameters.breakdown} mode="dropdown" title="" />
      </Zone>
    </Dashboard>
  );
}
