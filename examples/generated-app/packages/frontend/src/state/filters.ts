import { defineFilters } from '@rayfin-migrate/kit';

/** The filters a viewer changes: one per filter control (one for every sheet of its filter group) and one per sheet that filter actions target, each at its state in the workbook's saved state (where the app opens). A state is a predicate: every member (`all`), a list kept (`in`) or left out (`notIn`), none (`empty`), a range, or the selected marks (`tuples`). The query modules that read one re-run when it changes; controls set them through `useInput`, a chart's selection through the actions. */
export const filters = defineFilters({
  /** Set by selecting marks: the filter actions that target one sheet. */
  filterTotalsByRegion: {
    id: 'action:actfilter:Totals/Action1_Region',
    caption: 'Filter Totals by Region',
    shape: 'members',
    valueTypes: ['string'],
    source: { kind: 'action' },
    default: { kind: 'all' },
  },
});
