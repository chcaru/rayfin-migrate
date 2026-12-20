import { describe, expect, it } from 'vitest';

import { drawsFilled, filledAreas, layerTooltipText, regionIndex } from '../geo.js';
import type { AppInput, AppSelection, ChartSpec, MapSpec, MarkTextPart, QueryField, QueryModule, SheetModule } from '../input.js';
import { sheetModule } from '../sheet.js';

const regions = { US: ['regions/840.json'] };
const symbolsOverStates: MapSpec = {
  kind: 'symbol',
  location: 'city',
  background: 'countries.json',
  regions,
  layers: [
    { kind: 'symbol', location: 'city' },
    { kind: 'filled', location: 'state', area: 'stateArea', areas: ['regions/840.json'] },
  ],
};
const app = (map: MapSpec): AppInput => ({ sheets: [{ id: 's', chart: { layers: [], map } }] }) as unknown as AppInput;

describe('the outlines of a map with several layers', () => {
  it('are its filled layers\' although the map\'s own kind is its finest layer\'s', () => {
    expect(drawsFilled(symbolsOverStates)).toBe(true);
    expect(filledAreas(symbolsOverStates)).toEqual(['regions/840.json']);
    expect(regionIndex(app(symbolsOverStates), () => true)).toEqual(new Map([['US', ['regions/840.json']]]));
  });

  it('are none when every layer is a symbol', () => {
    const symbols: MapSpec = { ...symbolsOverStates, layers: [{ kind: 'symbol', location: 'city' }, { kind: 'symbol', location: 'state' }] };
    expect(drawsFilled(symbols)).toBe(false);
    expect(filledAreas(symbols)).toEqual([]);
    expect(regionIndex(app(symbols), () => true).size).toBe(0);
  });

  it('are the map\'s own when it has one layer', () => {
    const filled: MapSpec = { kind: 'filled', location: 'state', areas: ['countries.json'], regions };
    expect(filledAreas(filled)).toEqual(['countries.json']);
    expect(filledAreas({ ...filled, kind: 'symbol' })).toEqual([]);
  });
});

describe('one layer\'s tooltip on a map of several layers', () => {
  const grey = { color: '#787878' };
  const tooltip: MarkTextPart[] = [
    { kind: 'text', text: 'Region:\t', style: grey },
    { kind: 'field', field: 'region', continuous: false, style: { bold: true } },
    { kind: 'text', text: '\nTown:\t', style: grey },
    { kind: 'field', field: 'town', continuous: false },
    { kind: 'text', text: '\n', style: grey },
    { kind: 'text', text: 'Rate:\t' },
    { kind: 'field', field: 'rate', continuous: true },
    { kind: 'text', text: '\n\nA note' },
  ];

  it('keeps the lines with a field on the layer, and the lines of text only', () => {
    const region = layerTooltipText(tooltip, (f) => f === 'region');
    expect(region).toEqual([
      { kind: 'text', text: 'Region:\t', style: grey },
      { kind: 'field', field: 'region', continuous: false, style: { bold: true } },
      { kind: 'text', text: '\n', style: grey },
      { kind: 'text', text: '\n' },
      { kind: 'text', text: 'A note' },
    ]);
  });

  it('is the text unchanged when every field is on the layer', () => {
    expect(layerTooltipText(tooltip, () => true)).toBe(tooltip);
  });

  it('keeps a line of a parameter on every layer, and a parameter inside a line it keeps or drops', () => {
    const withParameter: MarkTextPart[] = [
      { kind: 'text', text: 'Year ' },
      { kind: 'parameter', input: 'year' },
      { kind: 'text', text: '\nCity ' },
      { kind: 'field', field: 'city', continuous: false },
      { kind: 'text', text: ' in ' },
      { kind: 'parameter', input: 'year' },
    ];
    expect(layerTooltipText(withParameter, (f) => f === 'region')).toEqual([
      { kind: 'text', text: 'Year ' },
      { kind: 'parameter', input: 'year' },
    ]);
    expect(layerTooltipText(withParameter, (f) => f === 'city')).toBe(withParameter);
  });
});

describe('the credit of a map placed by data whose licence requires one', () => {
  const field = (key: string, role: 'measure' | 'dimension', type: QueryField['type']): QueryField => ({
    key,
    instance: `${key}:qk`,
    tableauId: `[ds].[${key}:qk]`,
    column: `[${key}]`,
    type,
    role,
    title: key,
  });
  const query: QueryModule = {
    name: 'q',
    export: 'q',
    sheet: 's',
    fields: [field('city', 'dimension', 'string'), field('lat', 'measure', 'number'), field('lon', 'measure', 'number')],
  };
  const cities: MapSpec = { kind: 'symbol', location: 'city', latitude: 'lat', longitude: 'lon', background: 'countries.json' };
  const module = (map: MapSpec, layered = false): string => {
    const chart: ChartSpec = {
      layers: [{ planLayer: 0, mark: 'circle' }],
      map: layered ? { ...map, layers: [{ kind: 'symbol', location: 'city' }, { kind: 'symbol', location: 'city' }] } : map,
    };
    const sheet: SheetModule = { id: 's', name: 'S', component: 'S', file: 'sheets/S', domId: 's', query: 'q', plan: null, chart, blockers: [] };
    return sheetModule(sheet, query, { layer: 'grammar', chart }, []);
  };
  const imported = /^import \{ [^}]*\bGEONAMES_CREDIT\b[^}]*\} from '@rayfin-migrate\/kit';$/m;

  it('is the library\'s constant, on a map of one layer and on one of several', () => {
    for (const layered of [false, true]) {
      const code = module({ ...cities, credits: ['geonames'] }, layered);
      expect(code).toContain(' credit={GEONAMES_CREDIT}');
      expect(code).toMatch(imported);
    }
  });

  it('is absent from a map placed only by public-domain data', () => {
    for (const layered of [false, true]) {
      const code = module(cities, layered);
      expect(code).not.toContain('credit=');
      expect(code).not.toContain('GEONAMES_CREDIT');
    }
  });

  it('a map that is the source of actions hands them its selected marks, on one layer and on several', () => {
    const selection: AppSelection = { sheet: 's', export: 'sSelection', layerPanes: [1, 2], actions: ['a'] };
    for (const layered of [false, true]) {
      const chart: ChartSpec = {
        layers: [{ planLayer: 0, mark: 'circle' }],
        map: layered ? { ...cities, layers: [{ kind: 'symbol', location: 'city' }, { kind: 'symbol', location: 'city' }] } : cities,
      };
      const sheet: SheetModule = { id: 's', name: 'S', component: 'S', file: 'sheets/S', domId: 's', query: 'q', plan: null, chart, blockers: [] };
      const code = sheetModule(sheet, query, { layer: 'grammar', chart }, [], [], false, false, selection);
      expect(code).toContain(' selected={selected} onSelect={onSelect}');
      expect(code).toContain('const { selected, onSelect } = useSelectOn(sSelection);');
      expect(code).toContain("import { sSelection } from '../state/actions';");
      expect(code).not.toContain("import '../state/actions';");
      expect(module(cities, layered)).not.toContain('onSelect');
    }
  });
});

describe("a map's basemap", () => {
  const query: QueryModule = { name: 'q', export: 'q', sheet: 's', fields: [] };
  const module = (map: MapSpec): string => {
    const chart: ChartSpec = { layers: [{ planLayer: 0, mark: 'circle' }], map };
    const sheet: SheetModule = { id: 's', name: 'S', component: 'S', file: 'sheets/S', domId: 's', query: 'q', plan: null, chart, blockers: [] };
    return sheetModule(sheet, query, { layer: 'grammar', chart }, []);
  };
  const plain: MapSpec = { kind: 'symbol', background: 'countries.json' };

  it('is its style, washout and water, with its border lines parsed as lines', () => {
    const code = module({ ...plain, basemap: { style: 'normal', washout: 0.25, water: false, borders: ['borders.json', 'borders/840.json'] } });
    expect(code).toContain(" basemap={{ style: 'normal', washout: 0.25, water: false }}");
    expect(code).toContain(' borders={[geoBorders, geoBorders840]}');
    expect(code).toContain('const geoBorders840 = parseLines(geoBorders840Text); // geo/borders/840.json');
    expect(code).toContain('const geoCountries = parseGeography(geoCountriesText); // geo/countries.json');
    expect(code).toMatch(/^import \{ [^}]*\bparseLines\b[^}]*\} from '@rayfin-migrate\/kit';$/m);
    expect(code).toContain('Outlines and border lines bundled with the app');
  });

  it('leaves a map without one as it was', () => {
    const code = module(plain);
    expect(code).not.toContain('basemap=');
    expect(code).not.toContain('parseLines');
    expect(code).toMatch(/\bOutlines bundled with the app/);
    expect(code).not.toContain('border lines');
  });
});

describe("a map's opacity", () => {
  const query: QueryModule = { name: 'q', export: 'q', sheet: 's', fields: [] };
  const module = (map: MapSpec, opacity?: number): string => {
    const chart: ChartSpec = { layers: [{ planLayer: 0, mark: 'geoshape', ...(opacity === undefined ? {} : { opacity }) }], map };
    const sheet: SheetModule = { id: 's', name: 'S', component: 'S', file: 'sheets/S', domId: 's', query: 'q', plan: null, chart, blockers: [] };
    return sheetModule(sheet, query, { layer: 'grammar', chart }, []);
  };
  const filled: MapSpec = { kind: 'filled', areas: ['regions/840.json'] };

  it("is the library's default where the workbook writes none, and full where it writes 100%", () => {
    expect(module(filled)).not.toContain('opacity');
    expect(module({ ...filled, opaque: true })).toContain(' opacity={1}');
    expect(module({ ...filled, opaque: true }, 0.5)).toContain(' opacity={0.5}');
    const layered = (opaque: boolean): string => module({ ...filled, layers: [{ kind: 'filled', areas: ['regions/840.json'], opaque }] });
    expect(layered(false)).not.toContain('opacity');
    expect(layered(true)).toMatch(/\bopacity: 1\b/);
  });
});

describe("a map's label style", () => {
  const query: QueryModule = { name: 'q', export: 'q', sheet: 's', fields: [] };
  const module = (map: MapSpec): string => {
    const chart: ChartSpec = { layers: [{ planLayer: 0, mark: 'geoshape', labelColor: '#3495c0', labelFontSize: 20, labelBold: true }], map };
    const sheet: SheetModule = { id: 's', name: 'S', component: 'S', file: 'sheets/S', domId: 's', query: 'q', plan: null, chart, blockers: [] };
    return sheetModule(sheet, query, { layer: 'grammar', chart }, []);
  };
  const filled: MapSpec = { kind: 'filled', areas: ['regions/840.json'] };

  it("takes the worksheet's label size and weight with its colour, on a map of one layer and on one of several", () => {
    expect(module(filled)).toContain("labelStyle={{ color: '#3495c0', fontSize: 20, fontWeight: 'bold' }}");
    expect(module({ ...filled, layers: [{ kind: 'filled', areas: ['regions/840.json'] }] })).toContain("labelStyle: { color: '#3495c0', fontSize: 20, fontWeight: 'bold' }");
  });
});

describe("a map's halo", () => {
  const query: QueryModule = { name: 'q', export: 'q', sheet: 's', fields: [] };
  const module = (map: MapSpec): string => {
    const chart: ChartSpec = { layers: [{ planLayer: 0, mark: 'circle' }], map };
    const sheet: SheetModule = { id: 's', name: 'S', component: 'S', file: 'sheets/S', domId: 's', query: 'q', plan: null, chart, blockers: [] };
    return sheetModule(sheet, query, { layer: 'grammar', chart }, []);
  };
  const symbols: MapSpec = { kind: 'symbol', background: 'countries.json' };

  it("is drawn round a symbol layer that has one, and never round a filled one", () => {
    expect(module(symbols)).not.toContain('halo');
    expect(module({ ...symbols, halo: '#f0f0f0' })).toContain(' halo="#f0f0f0"');
    expect(module({ kind: 'filled', areas: ['regions/840.json'], halo: '#f0f0f0' })).not.toContain('halo');
    const layered = module({ ...symbols, layers: [{ kind: 'filled', areas: ['regions/840.json'], halo: '#000000' }, { kind: 'symbol', halo: '#f0f0f0' }] });
    expect(layered).toMatch(/\bhalo: '#f0f0f0'/);
    expect(layered).not.toContain('#000000');
  });

  it("passes a symbol map's mark size slider to the library, and never a filled one's", () => {
    expect(module(symbols)).not.toContain('markSize');
    expect(module({ ...symbols, markSize: 1.351 })).toContain(' markSize={1.351}');
    expect(module({ kind: 'filled', areas: ['regions/840.json'], markSize: 2 })).not.toContain('markSize');
    const layered = module({ ...symbols, layers: [{ kind: 'filled', areas: ['regions/840.json'] }, { kind: 'symbol', markSize: 2.175 }] });
    expect(layered).toMatch(/\bmarkSize: 2\.175\b/);
  });
});

describe("a symbol's border", () => {
  const query: QueryModule = { name: 'q', export: 'q', sheet: 's', fields: [] };
  const module = (map: MapSpec, border?: string): string => {
    const chart: ChartSpec = { layers: [{ planLayer: 0, mark: 'circle', ...(border === undefined ? {} : { border }) }], map };
    const sheet: SheetModule = { id: 's', name: 'S', component: 'S', file: 'sheets/S', domId: 's', query: 'q', plan: null, chart, blockers: [] };
    return sheetModule(sheet, query, { layer: 'grammar', chart }, []);
  };
  const symbols: MapSpec = { kind: 'symbol', background: 'countries.json' };

  it("is the worksheet's border colour, on one layer and on several, and none where it sets none", () => {
    expect(module(symbols, '#595d62')).toContain(' outline="#595d62"');
    expect(module(symbols)).not.toContain('outline=');
    expect(module({ ...symbols, layers: [{ kind: 'symbol' }] }, '#595d62')).toMatch(/\boutline: '#595d62'/);
    expect(module({ ...symbols, layers: [{ kind: 'symbol' }] })).not.toContain('outline:');
  });
});
describe("a map's text, line and invisible marks", () => {
  const order = { key: 'order', instance: 'none:Order:ok', tableauId: '[ds].[none:Order:ok]', column: 'T[Order]', type: 'number', role: 'dimension', title: 'Order' } as const;
  const query: QueryModule = { name: 'q', export: 'q', sheet: 's', fields: [order] };
  const module = (map: MapSpec, layer: Partial<ChartSpec['layers'][number]> = {}): string => {
    const chart: ChartSpec = { layers: [{ planLayer: 0, mark: 'circle', border: '#ffffff', ...layer }], map };
    const sheet: SheetModule = { id: 's', name: 'S', component: 'S', file: 'sheets/S', domId: 's', query: 'q', plan: null, chart, blockers: [] };
    return sheetModule(sheet, query, { layer: 'grammar', chart }, []);
  };

  it('hands a line its path, width and markers, as the grammar draws a line', () => {
    const line = { mark: 'line', path: { field: 'order', continuous: false }, lineWidth: 2, markers: true } as const;
    const code = module({ kind: 'path' }, line);
    expect(code).toContain(" kind=\"path\"");
    expect(code).toMatch(/ path=\{[^}]*\border\b/);
    expect(code).toContain(' lineWidth={2}');
    expect(code).toContain(' markers={true}');
    expect(code).not.toContain('outline=');
    const layered = module({ kind: 'path', layers: [{ kind: 'path' }] }, line);
    expect(layered).toMatch(/\{ kind: 'path'[^}]*, path: [^,]*order[^,]*, lineWidth: 2, markers: true/);
    expect(module({ kind: 'symbol' }, line)).not.toContain('lineWidth');
  });

  it("draws a blank custom shape as no symbol, with no outline, and text as text", () => {
    const none = module({ kind: 'symbol', shape: 'none' });
    expect(none).toContain(' shape="none"');
    expect(none).not.toContain('outline=');
    expect(module({ kind: 'symbol' })).toContain(' outline="#ffffff"');
    expect(module({ kind: 'symbol', layers: [{ kind: 'symbol', shape: 'none' }] })).toMatch(/\bshape: 'none'/);
    expect(module({ kind: 'text' }, { mark: 'text' })).toContain(' kind="text"');
    expect(module({ kind: 'text' }, { mark: 'text' })).toContain('A geographic map: text over');
  });
});
