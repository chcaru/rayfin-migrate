import { describe, expect, it } from 'vitest';

import { Imports } from '../code.js';
import type { AppParameter, Paragraph } from '../input.js';
import { labelHooks, paragraphs, plainText } from '../text.js';

const level: AppParameter = {
  key: 'dateLevel',
  input: {
    kind: 'parameter',
    id: 'fld:Parameters/Date level',
    parameter: '[Parameters].[Date level]',
    caption: 'Date level',
    valueType: 'integer',
    domain: {
      kind: 'list',
      values: [
        { kind: 'integer', value: 1 },
        { kind: 'integer', value: 2 },
      ],
    },
    default: { kind: 'integer', value: 1 },
  },
};

const title: Paragraph[] = [
  {
    runs: [
      { text: 'Sales by ' },
      {
        text: 'year',
        input: 'dateLevel',
        aliases: [
          { value: { kind: 'integer', value: 1 }, label: 'year' },
          { value: { kind: 'integer', value: 2 }, label: 'quarter' },
        ],
      },
      { text: ' level' },
    ],
  },
];

describe('a parameter in text', () => {
  it('reads the value through a hook declared once, with its aliases', () => {
    const imports = new Imports();
    const hooks = labelHooks([level], [title, title], 'sheets/Sales', imports);
    expect(hooks).toBe("  const dateLevelLabel = useParameterLabel(parameters.dateLevel, [[1, 'year'], [2, 'quarter']]);\n");
    expect(imports.toString()).toContain("import { parameters } from '../state/parameters';");
    expect(paragraphs(title)).toContain('{ text: dateLevelLabel }');
    expect(plainText(title)).toBeUndefined();
  });

  it('declares nothing for text without parameters', () => {
    const imports = new Imports();
    expect(labelHooks([level], [[{ runs: [{ text: 'Sales' }] }]], 'sheets/Sales', imports)).toBe('');
    expect(imports.toString()).toBe('');
  });
});

describe('a filter in text', () => {
  const region: AppParameter = {
    key: 'region',
    input: {
      kind: 'filter',
      id: 'control:region',
      caption: 'Region',
      shape: 'members',
      valueTypes: ['string'],
      source: { kind: 'control', filters: [], worksheets: [] },
      default: { kind: 'all' },
    },
  };
  const regionRun = { text: 'East', input: 'region' };

  it('reads a filter without aliases from the filter state', () => {
    const imports = new Imports();
    expect(labelHooks([region], [[{ runs: [regionRun] }]], 'sheets/Sales', imports))
      .toBe('  const regionLabel = useFilterLabel(filters.region);\n');
    expect(imports.toString()).toContain("import { filters } from '../state/filters';");
  });

  it('reads both inputs in one title, with typed aliases for the filter', () => {
    const regionTitle = {
      ...regionRun,
      aliases: [{ value: { kind: 'string' as const, value: 'East' }, label: 'Eastern' }],
    };
    const mixed = [{ runs: [...title[0]!.runs!, regionTitle] }];
    const imports = new Imports();
    expect(labelHooks([level, region], [mixed], 'sheets/Sales', imports)).toBe(
      "  const dateLevelLabel = useParameterLabel(parameters.dateLevel, [[1, 'year'], [2, 'quarter']]);\n"
      + "  const regionLabel = useFilterLabel(filters.region, [[{ kind: 'string', value: 'East' }, 'Eastern']]);\n",
    );
    expect(paragraphs(mixed)).toContain('{ text: regionLabel }');
  });

  it('rejects a text input that is neither a parameter nor a filter', () => {
    expect(() => labelHooks([level], [[{ runs: [regionRun] }]], 'sheets/Sales', new Imports()))
      .toThrow(/region, which is no parameter and no filter/);
  });
});

describe('a field in a chart title', () => {
  const byCustomer: Paragraph[] = [{ runs: [{ text: 'Sales of ' }, { text: '<[ds].[none:Customer:nk]>', field: 'customer' }] }];

  it("is the code the chart gives for the field's value", () => {
    expect(paragraphs(byCustomer, (key) => `viewValue(state.rows, fields.${key})`)).toBe(
      "[{ runs: [{ text: 'Sales of ' }, { text: viewValue(state.rows, fields.customer) }] }]",
    );
    expect(plainText(byCustomer)).toBeUndefined();
  });

  it('is refused outside a chart title', () => {
    expect(() => paragraphs(byCustomer)).toThrow(/outside a chart's title/);
  });
});
