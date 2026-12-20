import { describe, expect, it } from 'vitest';
import { areaLoader } from './regions.js';

const outline = (id: string): string => JSON.stringify({ type: 'FeatureCollection', features: [{ type: 'Feature', id, properties: { name: id, keys: [] }, geometry: null }] });

describe('areaLoader', () => {
  it('loads only the files the area ids name, each once', async () => {
    const calls: string[] = [];
    const file = (name: string, id: string) => (): Promise<string> => {
      calls.push(name);
      return Promise.resolve(outline(id));
    };
    const load = areaLoader(
      { 'regions/840.json': file('840', 'US-TX'), 'regions/630.json': file('630', 'PR-01'), 'regions/124.json': file('124', 'CA-ON') },
      { US: ['regions/630.json', 'regions/840.json'], CA: ['regions/124.json'] },
    );
    const first = await load(['US-TX', 'US-CA', 'XX-01', 'nodash']);
    expect(first.map((g) => g.features[0]?.id)).toEqual(['PR-01', 'US-TX']);
    await load(['US-NY', 'CA-ON']);
    expect(calls).toEqual(['630', '840', '124']);
  });
});
