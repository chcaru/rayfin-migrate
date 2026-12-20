import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { describe, expect, it } from 'vitest';

import { assemble } from '../assemble.js';
import { type Conformance, type ModuleConformance, type RequestConformanceCase, checkConformance } from '../conformance.js';
import { parseAppInput } from '../input.js';
import { defaultTemplate } from '../template.js';

const repo = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', '..');
const input = parseAppInput(readFileSync(join(repo, 'crates', 'assemble', 'tests', 'golden', 'app-input.json'), 'utf8'));
const root = join(repo, 'examples', 'generated-app');
const queries = join(root, 'packages', 'frontend', 'src', 'queries');
// The workbook's saved state: each input at its default.
const saved: RequestConformanceCase['state'] = Object.fromEntries((input.inputs ?? []).flatMap((i) => (i.input.default === undefined ? [] : [[i.input.id, i.input.default]])));

interface Statement {
  readonly name: string;
  readonly dax: string;
}

/** The golden app's own statements of `request-1` (`sales-by-breakdown`, then `segment-summary`) in the saved state. */
async function savedStatements(): Promise<{
  readonly breakdown: string;
  readonly segment: string;
  readonly text: string;
}> {
  const module = (await import(pathToFileURL(join(queries, 'request-1.ts')).href)) as {
    request1: {
      statements(state: typeof saved): readonly Statement[];
      text(state: typeof saved): string | undefined;
    };
  };
  const [breakdown, segment] = module.request1.statements(saved);
  const text = module.request1.text(saved);
  if (breakdown?.name !== 'sales-by-breakdown' || segment?.name !== 'segment-summary' || text === undefined) throw new Error('the golden example changed: request-1');
  return { breakdown: breakdown.dax, segment: segment.dax, text };
}

const member = (worksheet: string): { readonly worksheet: string; readonly columns: readonly never[] } => ({
  worksheet,
  columns: [],
});

function byName(modules: readonly ModuleConformance[]): Map<string, ModuleConformance> {
  return new Map(modules.map((m) => [m.query, m]));
}

// The app draws no component for a sheet the planner plans when the sheet is on no dashboard the
// app shows (or only in a tooltip): it is not in the app's input, has no query module and sends
// nothing. The plan's conformance still lists the fused groups and requests that hold it.
describe('the modules gate on sheets the app does not draw', { timeout: 60_000 }, () => {
  it('does not run a fused group whose members are all not drawn, nor a request left with nothing to send', async () => {
    const app = await assemble(input, defaultTemplate());
    const conformance: Conformance = {
      cases: [],
      excess: [],
      fused: [
        {
          fused: 'fused-7',
          label: 'saved',
          state: {},
          query: 'EVALUATE {1}\n',
          members: [member('ws:Hidden A'), member('ws:Hidden B')],
          rendered: 'EVALUATE {1}\n',
          renderedMembers: [member('ws:Hidden A'), member('ws:Hidden B')],
        },
      ],
      requests: [
        {
          dashboard: 'db:Hidden',
          request: 'request-3',
          label: 'saved',
          state: {},
          statements: [
            {
              kind: 'fused',
              fused: 'fused-7',
              members: [member('ws:Hidden A'), member('ws:Hidden B')],
            },
          ],
          query: 'EVALUATE {1}\n',
          rendered: 'EVALUATE {1}\n',
          parts: [
            {
              text: 'EVALUATE {1}\n',
              members: [
                { worksheet: 'ws:Hidden A', text: 'EVALUATE {2}\n' },
                { worksheet: 'ws:Hidden B', text: 'EVALUATE {3}\n' },
              ],
            },
          ],
        },
      ],
    };
    const result = await checkConformance(root, input, conformance, app.files);
    const modules = byName(result.modules);
    expect(modules.get('fused-7')).toMatchObject({
      worksheet: 'db:Hidden',
      agree: 0,
    });
    expect(modules.get('fused-7')?.notRun).toMatch(/ws:Hidden A \(not drawn: the app draws no component for it\), ws:Hidden B \(not drawn/u);
    expect(modules.get('request-3')).toMatchObject({
      worksheet: 'db:Hidden',
      agree: 0,
    });
    expect(modules.get('request-3')?.notRun).toMatch(/the app has no such request/u);
    expect(result.modules.filter((m) => m.failure !== undefined)).toEqual([]);
  });

  it("compares a request the app keeps with the plan's statements less those it leaves out", async () => {
    const app = await assemble(input, defaultTemplate());
    const own = await savedStatements();
    // The plan's request-1 holds a fused group of `segment-summary` and a sheet the app does not
    // draw: the app leaves the group out and sends `segment-summary`'s own query in its place.
    const statements: RequestConformanceCase['statements'] = [
      { kind: 'worksheet', worksheet: 'ws:Sales by Breakdown' },
      {
        kind: 'fused',
        fused: 'fused-8',
        members: [member('ws:Segment Summary'), member('ws:Hidden C')],
      },
    ];
    const planned = (parts: RequestConformanceCase['parts']): RequestConformanceCase => ({
      dashboard: 'db:Details',
      request: 'request-1',
      label: 'saved',
      state: saved,
      statements,
      query: 'EVALUATE {"the plan\'s whole request"}\n',
      rendered: 'EVALUATE {"the plan\'s whole request"}\n',
      ...(parts === undefined ? {} : { parts }),
    });
    const parts = (segment: string): RequestConformanceCase['parts'] => [
      { text: own.breakdown },
      {
        text: 'EVALUATE {"the fused query"}\n',
        members: [
          { worksheet: 'ws:Segment Summary', text: segment },
          { worksheet: 'ws:Hidden C', text: 'EVALUATE {4}\n' },
        ],
      },
    ];
    const check = async (cases: readonly RequestConformanceCase[]): Promise<ModuleConformance | undefined> =>
      byName((await checkConformance(root, input, { cases: [], excess: [], requests: cases }, app.files)).modules).get('request-1');

    expect(await check([planned(parts(own.segment))])).toMatchObject({
      states: 1,
      agree: 1,
      differences: [],
    });
    // The same rule finds a text the app does not send.
    const wrong = await check([planned(parts(own.segment.replace('SUM(', 'MAX(')))]);
    expect(wrong).toMatchObject({ states: 1, agree: 0 });
    expect(wrong?.differences[0]?.got).toEqual({
      kind: 'query',
      text: own.text,
    });
    // A file of before the parts were written cannot say what the app sends: not run, and why.
    const older = await check([planned(undefined)]);
    expect(older).toMatchObject({ agree: 0 });
    expect(older?.notRun).toMatch(/ws:Hidden C \(not drawn.*no statements' own texts/u);
  });
});
